    async fn submit_review(
        &self,
        owner_user_id: Uuid,
        asset_id: Uuid,
        version_id: Uuid,
        idempotency_key: Option<String>,
        request_id: Option<String>,
        correlation_id: Option<String>,
    ) -> AppAssetResult<ReviewRecordSummary> {
        let mut tx = self.pool.begin().await.map_err(map_asset_error)?;
        let asset_row = sqlx::query(
            r#"
            SELECT id, owner_user_id, status, review_version
            FROM data_assets
            WHERE id = $1 AND deleted_at IS NULL
            FOR UPDATE
            "#,
        )
        .bind(asset_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(map_asset_error)?
        .ok_or(AppAssetError::NotFound)?;
        let asset_owner: Uuid = asset_row
            .try_get("owner_user_id")
            .map_err(|_| AppAssetError::Internal)?;
        if asset_owner != owner_user_id {
            return Err(AppAssetError::Forbidden);
        }
        let asset_status: String = asset_row
            .try_get("status")
            .map_err(|_| AppAssetError::Internal)?;
        if !matches!(
            asset_status.as_str(),
            "profile_ready" | "changes_requested" | "rejected"
        ) {
            return Err(AppAssetError::Unprocessable(format!(
                "asset status cannot submit review: {asset_status}"
            )));
        }
        let idempotency_key = idempotency_key
            .map(|k| k.trim().to_string())
            .filter(|k| !k.is_empty());
        let request_id = request_id
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty());
        let correlation_id = correlation_id
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
            .or_else(|| request_id.clone());
        if let Some(ref idempotency_key) = idempotency_key {
            let existing = sqlx::query(
                r#"
                SELECT
                    id,
                    asset_id,
                    asset_version_id AS version_id,
                    COALESCE(reviewer_id, submitted_by) AS reviewer_user_id,
                    status AS review_status,
                    decision_reason AS review_comment,
                    decision_reason AS rejection_reason,
                    submitted_at,
                    decided_at AS reviewed_at,
                    created_at
                FROM asset_review_requests
                WHERE seller_id=$1 AND asset_id=$2 AND idempotency_key=$3
                ORDER BY created_at DESC
                LIMIT 1
                "#,
            )
            .bind(owner_user_id)
            .bind(asset_id)
            .bind(idempotency_key)
            .fetch_optional(&mut *tx)
            .await
            .map_err(map_asset_error)?;
            if let Some(existing) = existing {
                tx.commit().await.map_err(map_asset_error)?;
                return row_to_review_summary(&existing);
            }
        }

        let version_row = sqlx::query(
            r#"
            SELECT id, asset_id, status, schema_fingerprint, content_fingerprint
            FROM data_asset_versions
            WHERE id = $1 AND asset_id = $2
            LIMIT 1
            "#,
        )
        .bind(version_id)
        .bind(asset_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(map_asset_error)?
        .ok_or(AppAssetError::NotFound)?;
        let version_status: String = version_row
            .try_get("status")
            .map_err(|_| AppAssetError::Internal)?;
        if !matches!(
            version_status.as_str(),
            "profile_ready" | "changes_requested" | "rejected"
        ) {
            return Err(AppAssetError::Unprocessable(format!(
                "version status cannot submit review: {version_status}"
            )));
        }

        let source_file_ready_count: i64 = sqlx::query_scalar(
            r#"
            SELECT COUNT(1)::bigint
            FROM data_asset_files
            WHERE asset_id = $1
              AND version_id = $2
              AND file_role = 'source'
              AND upload_status = 'completed'
              AND ingestion_status = 'profiled'
              AND sha256 IS NOT NULL
            "#,
        )
        .bind(asset_id)
        .bind(version_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(map_asset_error)?;
        if source_file_ready_count <= 0 {
            return Err(AppAssetError::Unprocessable(
                "at least one profiled source file with hash is required".to_string(),
            ));
        }

        let has_quality_profile: bool = sqlx::query_scalar(
            r#"
            SELECT EXISTS(
                SELECT 1
                FROM data_quality_profiles
                WHERE asset_id = $1 AND version_id = $2
            )
            "#,
        )
        .bind(asset_id)
        .bind(version_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(map_asset_error)?;
        if !has_quality_profile {
            return Err(AppAssetError::Unprocessable(
                "quality profile not ready".to_string(),
            ));
        }

        let active_exists: bool = sqlx::query_scalar(
            r#"
            SELECT EXISTS(
                SELECT 1
                FROM asset_review_requests
                WHERE asset_id = $1
                  AND status IN ('pending_review', 'in_review')
            )
            "#,
        )
        .bind(asset_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(map_asset_error)?;
        if active_exists {
            return Err(AppAssetError::Conflict(
                "active review request already exists".to_string(),
            ));
        }

        let review_round: i32 = sqlx::query_scalar(
            "SELECT COALESCE(MAX(review_round), 0) + 1 FROM asset_review_requests WHERE asset_id = $1",
        )
        .bind(asset_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(map_asset_error)?;
        let review_request_id = Uuid::now_v7();

        let schema_fingerprint: Option<String> = version_row
            .try_get("schema_fingerprint")
            .map_err(|_| AppAssetError::Internal)?;
        let content_fingerprint: Option<String> = version_row
            .try_get("content_fingerprint")
            .map_err(|_| AppAssetError::Internal)?;
        let request_hash = format!(
            "{:x}",
            Sha256::digest(
                format!(
                    "{}:{}:{}:{}:{}",
                    review_request_id, asset_id, version_id, owner_user_id, review_round
                )
                .as_bytes()
            )
        );
        let quality_snapshot = serde_json::json!({
            "has_quality_profile": true
        });
        let asset_snapshot = serde_json::json!({
            "asset_id": asset_id,
            "asset_status": asset_status,
            "version_id": version_id,
            "version_status": version_status
        });

        let row = sqlx::query(
            r#"
            INSERT INTO asset_review_requests (
                id, asset_id, asset_version_id, seller_id, review_round, status,
                submitted_by, submitted_at, asset_snapshot, quality_snapshot,
                content_hash, metadata_hash, request_hash, idempotency_key, created_at, updated_at
            )
            VALUES (
                $1, $2, $3, $4, $5, 'pending_review',
                $4, NOW(), $6, $7,
                $8, $9, $10, $11, NOW(), NOW()
            )
            RETURNING id, asset_id, asset_version_id AS version_id, COALESCE(reviewer_id, submitted_by) AS reviewer_user_id,
                      status AS review_status, decision_reason AS review_comment, decision_reason AS rejection_reason,
                      submitted_at, decided_at AS reviewed_at, created_at
            "#,
        )
        .bind(review_request_id)
        .bind(asset_id)
        .bind(version_id)
        .bind(owner_user_id)
        .bind(review_round)
        .bind(asset_snapshot)
        .bind(quality_snapshot)
        .bind(content_fingerprint)
        .bind(schema_fingerprint)
        .bind(request_hash.clone())
        .bind(idempotency_key)
        .fetch_one(&mut *tx)
        .await
        .map_err(map_asset_error)?;

        let review_event_hash = format!(
            "{:x}",
            Sha256::digest(
                format!(
                    "{}:{}:{}:{}:{}",
                    review_request_id, owner_user_id, "submitted", review_round, request_hash
                )
                .as_bytes()
            )
        );
        sqlx::query(
            r#"
            INSERT INTO asset_review_events (
                id, review_request_id, asset_id, asset_version_id, actor_id, actor_role, action,
                from_status, to_status, comment, metadata, event_hash, correlation_id, request_id, created_at
            ) VALUES (
                $1, $2, $3, $4, $5, 'seller', $6,
                $7, 'pending_review', NULL, '{}'::jsonb, $8, $9, $10, NOW()
            )
            "#,
        )
        .bind(Uuid::now_v7())
        .bind(review_request_id)
        .bind(asset_id)
        .bind(version_id)
        .bind(owner_user_id)
        .bind(if review_round > 1 {
            "resubmitted"
        } else {
            "submitted"
        })
        .bind(asset_status.clone())
        .bind(review_event_hash)
        .bind(optional_uuid_from_string(&correlation_id))
        .bind(optional_uuid_from_string(&request_id))
        .execute(&mut *tx)
        .await
        .map_err(map_asset_error)?;

        sqlx::query(
            r#"
            UPDATE data_assets
            SET status='pending_review',
                review_status='pending_review',
                current_review_request_id=$2,
                submitted_for_review_at=NOW(),
                review_version=review_version + 1,
                updated_at=NOW()
            WHERE id=$1
            "#,
        )
        .bind(asset_id)
        .bind(review_request_id)
        .execute(&mut *tx)
        .await
        .map_err(map_asset_error)?;

        sqlx::query(
            "UPDATE data_asset_versions SET status='pending_review', updated_at=NOW() WHERE id=$1 AND asset_id=$2",
        )
        .bind(version_id)
        .bind(asset_id)
        .execute(&mut *tx)
        .await
        .map_err(map_asset_error)?;

        let audit_payload = serde_json::json!({
            "asset_id": asset_id,
            "asset_version_id": version_id,
            "review_request_id": review_request_id,
            "from_status": asset_status,
            "to_status": "pending_review",
            "decision_reason": null,
            "review_round": review_round,
            "actor_id": owner_user_id,
            "actor_role": "seller"
        });
        let audit_hash = format!(
            "{:x}",
            Sha256::digest(
                format!(
                    "{}:{}:{}:{}",
                    review_request_id, owner_user_id, "asset.review.submitted", review_round
                )
                .as_bytes()
            )
        );
        sqlx::query(
            r#"
            INSERT INTO audit_logs (
                id, actor_user_id, actor_role, action, resource_type, resource_id,
                request_id, correlation_id, payload, event_hash, created_at
            ) VALUES (
                $1, $2, 'seller', 'asset.review.submitted', 'asset_review', $3,
                $4, $5, $6, $7, NOW()
            )
            "#,
        )
        .bind(Uuid::now_v7())
        .bind(owner_user_id)
        .bind(review_request_id)
        .bind(request_id.clone())
        .bind(correlation_id.clone())
        .bind(audit_payload)
        .bind(audit_hash)
        .execute(&mut *tx)
        .await
        .map_err(map_asset_error)?;

        let subject = format!("hermes.{}.asset.review.requested.v1", self.nats_environment);
        let payload = serde_json::json!({
            "review_request_id": review_request_id,
            "asset_id": asset_id,
            "asset_version_id": version_id,
            "seller_id": owner_user_id,
            "reviewer_id": serde_json::Value::Null,
            "status": "pending_review",
            "decision_reason": serde_json::Value::Null,
            "review_round": review_round
        });
        sqlx::query(
            r#"
            INSERT INTO outbox_events (
                id, event_type, event_version, subject, aggregate_type, aggregate_id, actor_user_id,
                correlation_id, causation_id, payload, metadata, status, max_attempts, next_attempt_at, occurred_at, created_at, updated_at
            )
            VALUES (
                $1, 'asset.review.requested.v1', 1, $2, 'asset_review', $3, $4,
                $5, $6, $7, '{}'::jsonb, 'pending', 10, NOW(), NOW(), NOW(), NOW()
            )
            "#,
        )
        .bind(Uuid::now_v7())
        .bind(subject)
        .bind(review_request_id)
        .bind(owner_user_id)
        .bind(correlation_id)
        .bind(optional_uuid_from_string(&request_id))
        .bind(payload)
        .execute(&mut *tx)
        .await
        .map_err(map_asset_error)?;

        tx.commit().await.map_err(map_asset_error)?;
        row_to_review_summary(&row)
    }

    async fn list_review_queue(&self) -> AppAssetResult<Vec<ReviewRecordSummary>> {
        let rows = sqlx::query(
            r#"
            SELECT
                id,
                asset_id,
                asset_version_id AS version_id,
                COALESCE(reviewer_id, submitted_by) AS reviewer_user_id,
                status AS review_status,
                decision_reason AS review_comment,
                decision_reason AS rejection_reason,
                submitted_at,
                decided_at AS reviewed_at,
                created_at
            FROM asset_review_requests
            WHERE status = 'pending_review'
            ORDER BY submitted_at ASC
            "#,
        )
        .fetch_all(&self.pool)
        .await
        .map_err(map_asset_error)?;
        rows.iter().map(row_to_review_summary).collect()
    }

    async fn get_review_record(
        &self,
        asset_id: Uuid,
        version_id: Uuid,
    ) -> AppAssetResult<Option<ReviewRecordSummary>> {
        let row = sqlx::query(
            r#"
            SELECT
                id,
                asset_id,
                asset_version_id AS version_id,
                COALESCE(reviewer_id, submitted_by) AS reviewer_user_id,
                status AS review_status,
                decision_reason AS review_comment,
                decision_reason AS rejection_reason,
                submitted_at,
                decided_at AS reviewed_at,
                created_at
            FROM asset_review_requests
            WHERE asset_id=$1 AND asset_version_id=$2
            ORDER BY created_at DESC
            LIMIT 1
            "#,
        )
        .bind(asset_id)
        .bind(version_id)
        .fetch_optional(&self.pool)
        .await
        .map_err(map_asset_error)?;
        row.as_ref().map(row_to_review_summary).transpose()
    }

    async fn get_review_record_by_request_id(
        &self,
        review_request_id: Uuid,
    ) -> AppAssetResult<Option<ReviewRecordSummary>> {
        let row = sqlx::query(
            r#"
            SELECT
                id,
                asset_id,
                asset_version_id AS version_id,
                COALESCE(reviewer_id, submitted_by) AS reviewer_user_id,
                status AS review_status,
                decision_reason AS review_comment,
                decision_reason AS rejection_reason,
                submitted_at,
                decided_at AS reviewed_at,
                created_at
            FROM asset_review_requests
            WHERE id=$1
            LIMIT 1
            "#,
        )
        .bind(review_request_id)
        .fetch_optional(&self.pool)
        .await
        .map_err(map_asset_error)?;
        row.as_ref().map(row_to_review_summary).transpose()
    }

    async fn start_review(
        &self,
        reviewer_user_id: Uuid,
        asset_id: Uuid,
        version_id: Uuid,
        request_id: Option<String>,
        correlation_id: Option<String>,
    ) -> AppAssetResult<Option<ReviewRecordSummary>> {
        let request_id = request_id
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty());
        let correlation_id = correlation_id
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
            .or_else(|| request_id.clone());
        let mut tx = self.pool.begin().await.map_err(map_asset_error)?;

        let mut row = sqlx::query(
            r#"
            UPDATE asset_review_requests
            SET reviewer_id = COALESCE(reviewer_id, $1),
                status = 'in_review',
                assigned_at = COALESCE(assigned_at, NOW()),
                started_at = COALESCE(started_at, NOW()),
                updated_at = NOW()
            WHERE asset_id = $2
              AND asset_version_id = $3
              AND status = 'pending_review'
            RETURNING
                id, asset_id, asset_version_id AS version_id, seller_id,
                COALESCE(reviewer_id, submitted_by) AS reviewer_user_id,
                status AS review_status, decision_reason AS review_comment,
                decision_reason AS rejection_reason, submitted_at,
                decided_at AS reviewed_at, created_at, review_round
            "#,
        )
        .bind(reviewer_user_id)
        .bind(asset_id)
        .bind(version_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(map_asset_error)?;

        if let Some(ref review_row) = row {
            let review_request_id: Uuid = review_row
                .try_get("id")
                .map_err(|_| AppAssetError::Internal)?;
            let review_round: i32 = review_row
                .try_get("review_round")
                .map_err(|_| AppAssetError::Internal)?;

            sqlx::query(
                r#"
                UPDATE data_assets
                SET review_status = 'in_review',
                    updated_at = NOW()
                WHERE id = $1
                "#,
            )
            .bind(asset_id)
            .execute(&mut *tx)
            .await
            .map_err(map_asset_error)?;

            let event_hash = format!(
                "{:x}",
                Sha256::digest(
                    format!(
                        "{}:{}:{}:{}",
                        review_request_id, reviewer_user_id, "started", review_round
                    )
                    .as_bytes()
                )
            );
            sqlx::query(
                r#"
                INSERT INTO asset_review_events (
                    id, review_request_id, asset_id, asset_version_id, actor_id, actor_role, action,
                    from_status, to_status, comment, metadata, event_hash, correlation_id, request_id, created_at
                ) VALUES (
                    $1, $2, $3, $4, $5, 'admin', 'started',
                    'pending_review', 'in_review', NULL, '{}'::jsonb, $6, $7, $8, NOW()
                )
                ON CONFLICT (event_hash) DO NOTHING
                "#,
            )
            .bind(Uuid::now_v7())
            .bind(review_request_id)
            .bind(asset_id)
            .bind(version_id)
            .bind(reviewer_user_id)
            .bind(event_hash.clone())
            .bind(optional_uuid_from_string(&correlation_id))
            .bind(optional_uuid_from_string(&request_id))
            .execute(&mut *tx)
            .await
            .map_err(map_asset_error)?;

            let audit_payload = serde_json::json!({
                "asset_id": asset_id,
                "asset_version_id": version_id,
                "review_request_id": review_request_id,
                "from_status": "pending_review",
                "to_status": "in_review",
                "review_round": review_round,
                "actor_id": reviewer_user_id,
                "actor_role": "admin"
            });
            sqlx::query(
                r#"
                INSERT INTO audit_logs (
                    id, actor_user_id, actor_role, action, resource_type, resource_id,
                    request_id, correlation_id, payload, event_hash, created_at
                ) VALUES (
                    $1, $2, 'admin', 'asset.review.started', 'asset_review', $3,
                    $4, $5, $6, $7, NOW()
                )
                ON CONFLICT (event_hash) DO NOTHING
                "#,
            )
            .bind(Uuid::now_v7())
            .bind(reviewer_user_id)
            .bind(review_request_id)
            .bind(request_id.clone())
            .bind(correlation_id.clone())
            .bind(audit_payload)
            .bind(event_hash)
            .execute(&mut *tx)
            .await
            .map_err(map_asset_error)?;
        } else {
            row = sqlx::query(
                r#"
                SELECT
                    id, asset_id, asset_version_id AS version_id, seller_id,
                    COALESCE(reviewer_id, submitted_by) AS reviewer_user_id,
                    status AS review_status, decision_reason AS review_comment,
                    decision_reason AS rejection_reason, submitted_at,
                    decided_at AS reviewed_at, created_at, review_round
                FROM asset_review_requests
                WHERE asset_id = $1
                  AND asset_version_id = $2
                  AND status IN ('pending_review', 'in_review')
                ORDER BY created_at DESC
                LIMIT 1
                "#,
            )
            .bind(asset_id)
            .bind(version_id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(map_asset_error)?;
        }

        tx.commit().await.map_err(map_asset_error)?;
        row.as_ref().map(row_to_review_summary).transpose()
    }

    async fn approve_review(
        &self,
        reviewer_user_id: Uuid,
        asset_id: Uuid,
        version_id: Uuid,
        comment: Option<String>,
        request_id: Option<String>,
        correlation_id: Option<String>,
    ) -> AppAssetResult<Option<ReviewRecordSummary>> {
        let request_id = request_id
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty());
        let correlation_id = correlation_id
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
            .or_else(|| request_id.clone());
        let mut tx = self.pool.begin().await.map_err(map_asset_error)?;
        let active = sqlx::query(
            r#"
            SELECT id, seller_id, status, review_round
            FROM asset_review_requests
            WHERE asset_id=$1
              AND asset_version_id=$2
              AND status IN ('pending_review', 'in_review')
            ORDER BY created_at DESC
            LIMIT 1
            FOR UPDATE
            "#,
        )
        .bind(asset_id)
        .bind(version_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(map_asset_error)?;

        let Some(active) = active else {
            tx.commit().await.map_err(map_asset_error)?;
            return Ok(None);
        };
        let review_request_id: Uuid = active.try_get("id").map_err(|_| AppAssetError::Internal)?;
        let seller_id: Uuid = active
            .try_get("seller_id")
            .map_err(|_| AppAssetError::Internal)?;
        let review_round: i32 = active
            .try_get("review_round")
            .map_err(|_| AppAssetError::Internal)?;
        let from_status: String = active
            .try_get("status")
            .map_err(|_| AppAssetError::Internal)?;

        let row = sqlx::query(
            r#"
            UPDATE asset_review_requests
            SET reviewer_id=$1,
                status='approved',
                decision_reason=$2,
                decided_at=NOW(),
                updated_at=NOW()
            WHERE id=$3
            RETURNING
                id, asset_id, asset_version_id AS version_id, COALESCE(reviewer_id, submitted_by) AS reviewer_user_id,
                status AS review_status, decision_reason AS review_comment, decision_reason AS rejection_reason,
                submitted_at, decided_at AS reviewed_at, created_at
            "#,
        )
        .bind(reviewer_user_id)
        .bind(comment.clone())
        .bind(review_request_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(map_asset_error)?;

        {
            sqlx::query("UPDATE data_assets SET status='approved', review_status='approved', approved_at=NOW(), visibility='public', updated_at=NOW() WHERE id=$1")
                .bind(asset_id)
                .execute(&mut *tx)
                .await
                .map_err(map_asset_error)?;
            sqlx::query("UPDATE data_asset_versions SET status='approved', updated_at=NOW() WHERE id=$1 AND asset_id=$2")
                .bind(version_id)
                .bind(asset_id)
                .execute(&mut *tx)
                .await
                .map_err(map_asset_error)?;

            let event_hash = format!(
                "{:x}",
                Sha256::digest(
                    format!(
                        "{}:{}:{}:{}",
                        review_request_id, reviewer_user_id, "approved", review_round
                    )
                    .as_bytes()
                )
            );
            sqlx::query(
                r#"
                INSERT INTO asset_review_events (
                    id, review_request_id, asset_id, asset_version_id, actor_id, actor_role, action,
                    from_status, to_status, comment, metadata, event_hash, correlation_id, request_id, created_at
                ) VALUES (
                    $1, $2, $3, $4, $5, 'admin', 'approved',
                    $6, 'approved', $7, '{}'::jsonb, $8, $9, $10, NOW()
                )
                "#,
            )
            .bind(Uuid::now_v7())
            .bind(review_request_id)
            .bind(asset_id)
            .bind(version_id)
            .bind(reviewer_user_id)
            .bind(from_status.clone())
            .bind(comment.clone())
            .bind(event_hash)
            .bind(optional_uuid_from_string(&correlation_id))
            .bind(optional_uuid_from_string(&request_id))
            .execute(&mut *tx)
            .await
            .map_err(map_asset_error)?;

            let audit_payload = serde_json::json!({
                "asset_id": asset_id,
                "asset_version_id": version_id,
                "review_request_id": review_request_id,
                "from_status": from_status,
                "to_status": "approved",
                "decision_reason": comment,
                "review_round": review_round,
                "actor_id": reviewer_user_id,
                "actor_role": "admin"
            });
            let audit_hash = format!(
                "{:x}",
                Sha256::digest(
                    format!(
                        "{}:{}:{}:{}",
                        review_request_id, reviewer_user_id, "asset.review.approved", review_round
                    )
                    .as_bytes()
                )
            );
            sqlx::query(
                r#"
                INSERT INTO audit_logs (
                    id, actor_user_id, actor_role, action, resource_type, resource_id,
                    request_id, correlation_id, payload, event_hash, created_at
                ) VALUES (
                    $1, $2, 'admin', 'asset.review.approved', 'asset_review', $3,
                    $4, $5, $6, $7, NOW()
                )
                "#,
            )
            .bind(Uuid::now_v7())
            .bind(reviewer_user_id)
            .bind(review_request_id)
            .bind(request_id.clone())
            .bind(correlation_id.clone())
            .bind(audit_payload)
            .bind(audit_hash)
            .execute(&mut *tx)
            .await
            .map_err(map_asset_error)?;

            let subject = format!("hermes.{}.asset.review.approved.v1", self.nats_environment);
            let payload = serde_json::json!({
                "review_request_id": review_request_id,
                "asset_id": asset_id,
                "asset_version_id": version_id,
                "seller_id": seller_id,
                "reviewer_id": reviewer_user_id,
                "status": "approved",
                "decision_reason": comment,
                "review_round": review_round
            });
            sqlx::query(
                r#"
                INSERT INTO outbox_events (
                    id, event_type, event_version, subject, aggregate_type, aggregate_id, actor_user_id,
                    correlation_id, causation_id, payload, metadata, status, max_attempts, next_attempt_at, occurred_at, created_at, updated_at
                )
                VALUES (
                    $1, 'asset.review.approved.v1', 1, $2, 'asset_review', $3, $4,
                    $5, $6, $7, '{}'::jsonb, 'pending', 10, NOW(), NOW(), NOW(), NOW()
                )
                "#,
            )
            .bind(Uuid::now_v7())
            .bind(subject)
            .bind(review_request_id)
            .bind(reviewer_user_id)
            .bind(correlation_id.clone())
            .bind(optional_uuid_from_string(&request_id))
            .bind(payload)
            .execute(&mut *tx)
            .await
            .map_err(map_asset_error)?;
        }
        tx.commit().await.map_err(map_asset_error)?;
        row_to_review_summary(&row).map(Some)
    }

    async fn reject_review(
        &self,
        reviewer_user_id: Uuid,
        asset_id: Uuid,
        version_id: Uuid,
        comment: Option<String>,
        rejection_reason: String,
        request_id: Option<String>,
        correlation_id: Option<String>,
    ) -> AppAssetResult<Option<ReviewRecordSummary>> {
        let request_id = request_id
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty());
        let correlation_id = correlation_id
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
            .or_else(|| request_id.clone());
        let mut tx = self.pool.begin().await.map_err(map_asset_error)?;
        let active = sqlx::query(
            r#"
            SELECT id, seller_id, status, review_round
            FROM asset_review_requests
            WHERE asset_id=$1
              AND asset_version_id=$2
              AND status IN ('pending_review', 'in_review')
            ORDER BY created_at DESC
            LIMIT 1
            FOR UPDATE
            "#,
        )
        .bind(asset_id)
        .bind(version_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(map_asset_error)?;

        let Some(active) = active else {
            tx.commit().await.map_err(map_asset_error)?;
            return Ok(None);
        };
        let review_request_id: Uuid = active.try_get("id").map_err(|_| AppAssetError::Internal)?;
        let review_round: i32 = active
            .try_get("review_round")
            .map_err(|_| AppAssetError::Internal)?;
        let seller_id: Uuid = active
            .try_get("seller_id")
            .map_err(|_| AppAssetError::Internal)?;
        let from_status: String = active
            .try_get("status")
            .map_err(|_| AppAssetError::Internal)?;

        let row = sqlx::query(
            r#"
            UPDATE asset_review_requests
            SET reviewer_id=$1,
                status='rejected',
                decision_reason=$2,
                decided_at=NOW(),
                updated_at=NOW()
            WHERE id=$3
            RETURNING
                id, asset_id, asset_version_id AS version_id, COALESCE(reviewer_id, submitted_by) AS reviewer_user_id,
                status AS review_status, decision_reason AS review_comment, decision_reason AS rejection_reason,
                submitted_at, decided_at AS reviewed_at, created_at
            "#,
        )
        .bind(reviewer_user_id)
        .bind(rejection_reason.clone())
        .bind(review_request_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(map_asset_error)?;

        {
            sqlx::query("UPDATE data_assets SET status='rejected', review_status='rejected', rejected_at=NOW(), updated_at=NOW() WHERE id=$1")
                .bind(asset_id)
                .execute(&mut *tx)
                .await
                .map_err(map_asset_error)?;
            sqlx::query("UPDATE data_asset_versions SET status='rejected', updated_at=NOW() WHERE id=$1 AND asset_id=$2")
                .bind(version_id)
                .bind(asset_id)
                .execute(&mut *tx)
                .await
                .map_err(map_asset_error)?;
            let event_hash = format!(
                "{:x}",
                Sha256::digest(
                    format!(
                        "{}:{}:{}:{}",
                        review_request_id, reviewer_user_id, "rejected", review_round
                    )
                    .as_bytes()
                )
            );
            sqlx::query(
                r#"
                INSERT INTO asset_review_events (
                    id, review_request_id, asset_id, asset_version_id, actor_id, actor_role, action,
                    from_status, to_status, comment, metadata, event_hash, correlation_id, request_id, created_at
                ) VALUES (
                    $1, $2, $3, $4, $5, 'admin', 'rejected',
                    $6, 'rejected', $7, '{}'::jsonb, $8, $9, $10, NOW()
                )
                "#,
            )
            .bind(Uuid::now_v7())
            .bind(review_request_id)
            .bind(asset_id)
            .bind(version_id)
            .bind(reviewer_user_id)
            .bind(from_status.clone())
            .bind(comment.clone())
            .bind(event_hash)
            .bind(optional_uuid_from_string(&correlation_id))
            .bind(optional_uuid_from_string(&request_id))
            .execute(&mut *tx)
            .await
            .map_err(map_asset_error)?;

            let audit_payload = serde_json::json!({
                "asset_id": asset_id,
                "asset_version_id": version_id,
                "review_request_id": review_request_id,
                "from_status": from_status,
                "to_status": "rejected",
                "decision_reason": rejection_reason,
                "review_round": review_round,
                "actor_id": reviewer_user_id,
                "actor_role": "admin"
            });
            let audit_hash = format!(
                "{:x}",
                Sha256::digest(
                    format!(
                        "{}:{}:{}:{}",
                        review_request_id, reviewer_user_id, "asset.review.rejected", review_round
                    )
                    .as_bytes()
                )
            );
            sqlx::query(
                r#"
                INSERT INTO audit_logs (
                    id, actor_user_id, actor_role, action, resource_type, resource_id,
                    request_id, correlation_id, payload, event_hash, created_at
                ) VALUES (
                    $1, $2, 'admin', 'asset.review.rejected', 'asset_review', $3,
                    $4, $5, $6, $7, NOW()
                )
                "#,
            )
            .bind(Uuid::now_v7())
            .bind(reviewer_user_id)
            .bind(review_request_id)
            .bind(request_id.clone())
            .bind(correlation_id.clone())
            .bind(audit_payload)
            .bind(audit_hash)
            .execute(&mut *tx)
            .await
            .map_err(map_asset_error)?;

            let subject = format!("hermes.{}.asset.review.rejected.v1", self.nats_environment);
            let payload = serde_json::json!({
                "review_request_id": review_request_id,
                "asset_id": asset_id,
                "asset_version_id": version_id,
                "seller_id": seller_id,
                "reviewer_id": reviewer_user_id,
                "status": "rejected",
                "decision_reason": rejection_reason,
                "review_round": review_round
            });
            sqlx::query(
                r#"
                INSERT INTO outbox_events (
                    id, event_type, event_version, subject, aggregate_type, aggregate_id, actor_user_id,
                    correlation_id, causation_id, payload, metadata, status, max_attempts, next_attempt_at, occurred_at, created_at, updated_at
                )
                VALUES (
                    $1, 'asset.review.rejected.v1', 1, $2, 'asset_review', $3, $4,
                    $5, $6, $7, '{}'::jsonb, 'pending', 10, NOW(), NOW(), NOW(), NOW()
                )
                "#,
            )
            .bind(Uuid::now_v7())
            .bind(subject)
            .bind(review_request_id)
            .bind(reviewer_user_id)
            .bind(correlation_id.clone())
            .bind(optional_uuid_from_string(&request_id))
            .bind(payload)
            .execute(&mut *tx)
            .await
            .map_err(map_asset_error)?;
        }

        tx.commit().await.map_err(map_asset_error)?;
        row_to_review_summary(&row).map(Some)
    }

    async fn request_changes_review(
        &self,
        reviewer_user_id: Uuid,
        asset_id: Uuid,
        version_id: Uuid,
        comment: Option<String>,
        reason: Option<String>,
        change_requirements: Vec<ChangeRequirementItem>,
        request_id: Option<String>,
        correlation_id: Option<String>,
    ) -> AppAssetResult<Option<ReviewRecordSummary>> {
        let comment = normalize_optional_non_empty(comment);
        let reason = normalize_optional_non_empty(reason);
        let effective_reason = derive_change_decision_reason(reason.clone(), comment.clone());
        let requirements_payload = build_change_requirements_payload(reason, &change_requirements);
        let request_id = request_id
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty());
        let correlation_id = correlation_id
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
            .or_else(|| request_id.clone());
        let mut tx = self.pool.begin().await.map_err(map_asset_error)?;
        let active = sqlx::query(
            r#"
            SELECT id, seller_id, status, review_round
            FROM asset_review_requests
            WHERE asset_id=$1
              AND asset_version_id=$2
              AND status IN ('pending_review', 'in_review')
            ORDER BY created_at DESC
            LIMIT 1
            FOR UPDATE
            "#,
        )
        .bind(asset_id)
        .bind(version_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(map_asset_error)?;

        let Some(active) = active else {
            tx.commit().await.map_err(map_asset_error)?;
            return Ok(None);
        };
        let review_request_id: Uuid = active.try_get("id").map_err(|_| AppAssetError::Internal)?;
        let review_round: i32 = active
            .try_get("review_round")
            .map_err(|_| AppAssetError::Internal)?;
        let seller_id: Uuid = active
            .try_get("seller_id")
            .map_err(|_| AppAssetError::Internal)?;
        let from_status: String = active
            .try_get("status")
            .map_err(|_| AppAssetError::Internal)?;

        let row = sqlx::query(
            r#"
            UPDATE asset_review_requests
            SET reviewer_id=$1,
                status='changes_requested',
                decision_reason=$2,
                change_requirements=$3,
                decided_at=NOW(),
                updated_at=NOW()
            WHERE id=$4
            RETURNING
                id, asset_id, asset_version_id AS version_id, COALESCE(reviewer_id, submitted_by) AS reviewer_user_id,
                status AS review_status, decision_reason AS review_comment, decision_reason AS rejection_reason,
                submitted_at, decided_at AS reviewed_at, created_at
            "#,
        )
        .bind(reviewer_user_id)
        .bind(effective_reason.clone())
        .bind(requirements_payload.clone())
        .bind(review_request_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(map_asset_error)?;

        {
            sqlx::query("UPDATE data_assets SET status='changes_requested', review_status='changes_requested', updated_at=NOW() WHERE id=$1")
                .bind(asset_id)
                .execute(&mut *tx)
                .await
                .map_err(map_asset_error)?;
            sqlx::query("UPDATE data_asset_versions SET status='changes_requested', updated_at=NOW() WHERE id=$1 AND asset_id=$2")
                .bind(version_id)
                .bind(asset_id)
                .execute(&mut *tx)
                .await
                .map_err(map_asset_error)?;
            let event_hash = format!(
                "{:x}",
                Sha256::digest(
                    format!(
                        "{}:{}:{}:{}",
                        review_request_id, reviewer_user_id, "changes_requested", review_round
                    )
                    .as_bytes()
                )
            );
            sqlx::query(
                r#"
                INSERT INTO asset_review_events (
                    id, review_request_id, asset_id, asset_version_id, actor_id, actor_role, action,
                    from_status, to_status, comment, metadata, event_hash, correlation_id, request_id, created_at
                ) VALUES (
                    $1, $2, $3, $4, $5, 'admin', 'changes_requested',
                    $6, 'changes_requested', $7, '{}'::jsonb, $8, $9, $10, NOW()
                )
                "#,
            )
            .bind(Uuid::now_v7())
            .bind(review_request_id)
            .bind(asset_id)
            .bind(version_id)
            .bind(reviewer_user_id)
            .bind(from_status.clone())
            .bind(comment.clone())
            .bind(event_hash)
            .bind(optional_uuid_from_string(&correlation_id))
            .bind(optional_uuid_from_string(&request_id))
            .execute(&mut *tx)
            .await
            .map_err(map_asset_error)?;

            let audit_payload = serde_json::json!({
                "asset_id": asset_id,
                "asset_version_id": version_id,
                "review_request_id": review_request_id,
                "from_status": from_status,
                "to_status": "changes_requested",
                "decision_reason": effective_reason,
                "change_requirements": requirements_payload,
                "review_round": review_round,
                "actor_id": reviewer_user_id,
                "actor_role": "admin"
            });
            let audit_hash = format!(
                "{:x}",
                Sha256::digest(
                    format!(
                        "{}:{}:{}:{}",
                        review_request_id,
                        reviewer_user_id,
                        "asset.review.changes_requested",
                        review_round
                    )
                    .as_bytes()
                )
            );
            sqlx::query(
                r#"
                INSERT INTO audit_logs (
                    id, actor_user_id, actor_role, action, resource_type, resource_id,
                    request_id, correlation_id, payload, event_hash, created_at
                ) VALUES (
                    $1, $2, 'admin', 'asset.review.changes_requested', 'asset_review', $3,
                    $4, $5, $6, $7, NOW()
                )
                "#,
            )
            .bind(Uuid::now_v7())
            .bind(reviewer_user_id)
            .bind(review_request_id)
            .bind(request_id.clone())
            .bind(correlation_id.clone())
            .bind(audit_payload)
            .bind(audit_hash)
            .execute(&mut *tx)
            .await
            .map_err(map_asset_error)?;

            let subject = format!(
                "hermes.{}.asset.review.changes_requested.v1",
                self.nats_environment
            );
            let payload = serde_json::json!({
                "review_request_id": review_request_id,
                "asset_id": asset_id,
                "asset_version_id": version_id,
                "seller_id": seller_id,
                "reviewer_id": reviewer_user_id,
                "status": "changes_requested",
                "decision_reason": effective_reason,
                "change_requirements": requirements_payload,
                "review_round": review_round
            });
            sqlx::query(
                r#"
                INSERT INTO outbox_events (
                    id, event_type, event_version, subject, aggregate_type, aggregate_id, actor_user_id,
                    correlation_id, causation_id, payload, metadata, status, max_attempts, next_attempt_at, occurred_at, created_at, updated_at
                )
                VALUES (
                    $1, 'asset.review.changes_requested.v1', 1, $2, 'asset_review', $3, $4,
                    $5, $6, $7, '{}'::jsonb, 'pending', 10, NOW(), NOW(), NOW(), NOW()
                )
                "#,
            )
            .bind(Uuid::now_v7())
            .bind(subject)
            .bind(review_request_id)
            .bind(reviewer_user_id)
            .bind(correlation_id.clone())
            .bind(optional_uuid_from_string(&request_id))
            .bind(payload)
            .execute(&mut *tx)
            .await
            .map_err(map_asset_error)?;
        }

        tx.commit().await.map_err(map_asset_error)?;
        row_to_review_summary(&row).map(Some)
    }

    async fn get_review_status(
        &self,
        owner_user_id: Uuid,
        asset_id: Uuid,
    ) -> AppAssetResult<Option<ReviewStatusSummary>> {
        let row = sqlx::query(
            r#"
            SELECT
                a.id AS asset_id,
                a.status AS asset_status,
                a.review_status AS review_status,
                a.review_version AS review_version,
                rr.id AS review_request_id,
                rr.status AS current_status,
                rr.review_round AS current_round,
                rr.submitted_at AS current_submitted_at,
                rr.reviewer_id AS current_reviewer_id,
                rr.decided_at AS current_decided_at,
                rr.decision_reason AS current_decision_reason
            FROM data_assets a
            LEFT JOIN asset_review_requests rr ON rr.id = a.current_review_request_id
            WHERE a.id = $1
              AND a.owner_user_id = $2
              AND a.deleted_at IS NULL
            LIMIT 1
            "#,
        )
        .bind(asset_id)
        .bind(owner_user_id)
        .fetch_optional(&self.pool)
        .await
        .map_err(map_asset_error)?;
        let Some(row) = row else {
            return Ok(None);
        };

        let current_review = row
            .try_get::<Option<Uuid>, _>("review_request_id")
            .map_err(|_| AppAssetError::Internal)?
            .map(|review_request_id| -> AppAssetResult<ReviewStatusCurrent> {
                Ok(ReviewStatusCurrent {
                    review_request_id,
                    status: row
                        .try_get("current_status")
                        .map_err(|_| AppAssetError::Internal)?,
                    review_round: row
                        .try_get("current_round")
                        .map_err(|_| AppAssetError::Internal)?,
                    submitted_at: row
                        .try_get("current_submitted_at")
                        .map_err(|_| AppAssetError::Internal)?,
                    reviewer_id: row
                        .try_get("current_reviewer_id")
                        .map_err(|_| AppAssetError::Internal)?,
                    decided_at: row
                        .try_get("current_decided_at")
                        .map_err(|_| AppAssetError::Internal)?,
                    decision_reason: row
                        .try_get("current_decision_reason")
                        .map_err(|_| AppAssetError::Internal)?,
                })
            })
            .transpose()?;

        Ok(Some(ReviewStatusSummary {
            asset_id: row
                .try_get("asset_id")
                .map_err(|_| AppAssetError::Internal)?,
            asset_status: row
                .try_get("asset_status")
                .map_err(|_| AppAssetError::Internal)?,
            review_status: row
                .try_get("review_status")
                .map_err(|_| AppAssetError::Internal)?,
            review_version: row
                .try_get("review_version")
                .map_err(|_| AppAssetError::Internal)?,
            current_review,
        }))
    }

    async fn list_review_history(
        &self,
        owner_user_id: Uuid,
        asset_id: Uuid,
    ) -> AppAssetResult<Vec<ReviewHistoryItem>> {
        let rows = sqlx::query(
            r#"
            SELECT
                rr.id AS review_request_id,
                rr.review_round,
                rr.status,
                rr.submitted_at,
                rr.decided_at,
                rr.decision_reason
            FROM asset_review_requests rr
            JOIN data_assets a ON a.id = rr.asset_id
            WHERE rr.asset_id = $1
              AND a.owner_user_id = $2
              AND a.deleted_at IS NULL
            ORDER BY rr.created_at DESC
            "#,
        )
        .bind(asset_id)
        .bind(owner_user_id)
        .fetch_all(&self.pool)
        .await
        .map_err(map_asset_error)?;
        rows.iter().map(row_to_review_history_item).collect()
    }

    async fn cancel_review(
        &self,
        owner_user_id: Uuid,
        asset_id: Uuid,
        request_id: Option<String>,
        correlation_id: Option<String>,
    ) -> AppAssetResult<Option<ReviewRecordSummary>> {
        let request_id = request_id
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty());
        let correlation_id = correlation_id
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
            .or_else(|| request_id.clone());
        let mut tx = self.pool.begin().await.map_err(map_asset_error)?;

        let review_row = sqlx::query(
            r#"
            SELECT id, asset_version_id, status, review_round
            FROM asset_review_requests
            WHERE asset_id=$1
              AND seller_id=$2
              AND status IN ('pending_review', 'in_review')
            ORDER BY created_at DESC
            LIMIT 1
            FOR UPDATE
            "#,
        )
        .bind(asset_id)
        .bind(owner_user_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(map_asset_error)?;
        let Some(review_row) = review_row else {
            tx.commit().await.map_err(map_asset_error)?;
            return Ok(None);
        };

        let review_request_id: Uuid = review_row
            .try_get("id")
            .map_err(|_| AppAssetError::Internal)?;
        let version_id: Uuid = review_row
            .try_get("asset_version_id")
            .map_err(|_| AppAssetError::Internal)?;
        let from_status: String = review_row
            .try_get("status")
            .map_err(|_| AppAssetError::Internal)?;
        let review_round: i32 = review_row
            .try_get("review_round")
            .map_err(|_| AppAssetError::Internal)?;

        let row = sqlx::query(
            r#"
            UPDATE asset_review_requests
            SET status='cancelled',
                decision_reason = COALESCE(decision_reason, 'cancelled by seller'),
                decided_at = NOW(),
                updated_at = NOW()
            WHERE id = $1
            RETURNING
                id, asset_id, asset_version_id AS version_id,
                COALESCE(reviewer_id, submitted_by) AS reviewer_user_id,
                status AS review_status, decision_reason AS review_comment,
                decision_reason AS rejection_reason, submitted_at,
                decided_at AS reviewed_at, created_at
            "#,
        )
        .bind(review_request_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(map_asset_error)?;

        if row.is_some() {
            sqlx::query(
                r#"
                UPDATE data_assets
                SET status = 'profile_ready',
                    review_status = 'cancelled',
                    current_review_request_id = NULL,
                    updated_at = NOW()
                WHERE id = $1
                "#,
            )
            .bind(asset_id)
            .execute(&mut *tx)
            .await
            .map_err(map_asset_error)?;

            sqlx::query(
                r#"
                UPDATE data_asset_versions
                SET status = 'profile_ready', updated_at = NOW()
                WHERE id = $1 AND asset_id = $2
                "#,
            )
            .bind(version_id)
            .bind(asset_id)
            .execute(&mut *tx)
            .await
            .map_err(map_asset_error)?;

            let event_hash = format!(
                "{:x}",
                Sha256::digest(
                    format!(
                        "{}:{}:{}:{}",
                        review_request_id, owner_user_id, "cancelled", review_round
                    )
                    .as_bytes()
                )
            );
            sqlx::query(
                r#"
                INSERT INTO asset_review_events (
                    id, review_request_id, asset_id, asset_version_id, actor_id, actor_role, action,
                    from_status, to_status, comment, metadata, event_hash, correlation_id, request_id, created_at
                ) VALUES (
                    $1, $2, $3, $4, $5, 'seller', 'cancelled',
                    $6, 'cancelled', NULL, '{}'::jsonb, $7, $8, $9, NOW()
                )
                "#,
            )
            .bind(Uuid::now_v7())
            .bind(review_request_id)
            .bind(asset_id)
            .bind(version_id)
            .bind(owner_user_id)
            .bind(from_status.clone())
            .bind(event_hash.clone())
            .bind(optional_uuid_from_string(&correlation_id))
            .bind(optional_uuid_from_string(&request_id))
            .execute(&mut *tx)
            .await
            .map_err(map_asset_error)?;

            let audit_payload = serde_json::json!({
                "asset_id": asset_id,
                "asset_version_id": version_id,
                "review_request_id": review_request_id,
                "from_status": from_status,
                "to_status": "cancelled",
                "review_round": review_round,
                "actor_id": owner_user_id,
                "actor_role": "seller"
            });
            let audit_hash = format!(
                "{:x}",
                Sha256::digest(
                    format!(
                        "{}:{}:{}:{}",
                        review_request_id, owner_user_id, "asset.review.cancelled", review_round
                    )
                    .as_bytes()
                )
            );
            sqlx::query(
                r#"
                INSERT INTO audit_logs (
                    id, actor_user_id, actor_role, action, resource_type, resource_id,
                    request_id, correlation_id, payload, event_hash, created_at
                ) VALUES (
                    $1, $2, 'seller', 'asset.review.cancelled', 'asset_review', $3,
                    $4, $5, $6, $7, NOW()
                )
                "#,
            )
            .bind(Uuid::now_v7())
            .bind(owner_user_id)
            .bind(review_request_id)
            .bind(request_id.clone())
            .bind(correlation_id.clone())
            .bind(audit_payload)
            .bind(audit_hash)
            .execute(&mut *tx)
            .await
            .map_err(map_asset_error)?;

            let subject = format!("hermes.{}.asset.review.cancelled.v1", self.nats_environment);
            let payload = serde_json::json!({
                "review_request_id": review_request_id,
                "asset_id": asset_id,
                "asset_version_id": version_id,
                "seller_id": owner_user_id,
                "reviewer_id": serde_json::Value::Null,
                "status": "cancelled",
                "decision_reason": "cancelled by seller",
                "review_round": review_round
            });
            sqlx::query(
                r#"
                INSERT INTO outbox_events (
                    id, event_type, event_version, subject, aggregate_type, aggregate_id, actor_user_id,
                    correlation_id, causation_id, payload, metadata, status, max_attempts, next_attempt_at, occurred_at, created_at, updated_at
                )
                VALUES (
                    $1, 'asset.review.cancelled.v1', 1, $2, 'asset_review', $3, $4,
                    $5, $6, $7, '{}'::jsonb, 'pending', 10, NOW(), NOW(), NOW(), NOW()
                )
                "#,
            )
            .bind(Uuid::now_v7())
            .bind(subject)
            .bind(review_request_id)
            .bind(owner_user_id)
            .bind(correlation_id)
            .bind(optional_uuid_from_string(&request_id))
            .bind(payload)
            .execute(&mut *tx)
            .await
            .map_err(map_asset_error)?;
        }

        tx.commit().await.map_err(map_asset_error)?;
        row.as_ref().map(row_to_review_summary).transpose()
    }

    async fn suspend_asset(
        &self,
        reviewer_user_id: Uuid,
        asset_id: Uuid,
        request_id: Option<String>,
        correlation_id: Option<String>,
    ) -> AppAssetResult<Option<AssetSummary>> {
        let request_id = request_id
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty());
        let correlation_id = correlation_id
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
            .or_else(|| request_id.clone());
        let mut tx = self.pool.begin().await.map_err(map_asset_error)?;
        let row = sqlx::query(
            "UPDATE data_assets SET status='suspended', updated_at=NOW() WHERE id=$1 RETURNING *",
        )
        .bind(asset_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(map_asset_error)?;
        let out = row.as_ref().map(row_to_asset_summary).transpose()?;
        if out.is_some() {
            let payload = serde_json::json!({
                "asset_id": asset_id,
                "reviewer_user_id": reviewer_user_id,
                "to_status": "suspended"
            });
            let audit_hash = format!(
                "{:x}",
                Sha256::digest(
                    format!("{}:{}:{}", asset_id, reviewer_user_id, "asset.suspended").as_bytes()
                )
            );
            sqlx::query(
                r#"
                INSERT INTO audit_logs (
                    id, actor_user_id, actor_role, action, resource_type, resource_id,
                    request_id, correlation_id, payload, event_hash, created_at
                ) VALUES (
                    $1, $2, 'admin', 'asset.suspended', 'asset', $3,
                    $4, $5, $6, $7, NOW()
                )
                ON CONFLICT (event_hash) DO NOTHING
                "#,
            )
            .bind(Uuid::now_v7())
            .bind(reviewer_user_id)
            .bind(asset_id)
            .bind(request_id.clone())
            .bind(correlation_id.clone())
            .bind(payload)
            .bind(audit_hash)
            .execute(&mut *tx)
            .await
            .map_err(map_asset_error)?;
        }
        tx.commit().await.map_err(map_asset_error)?;
        Ok(out)
    }

