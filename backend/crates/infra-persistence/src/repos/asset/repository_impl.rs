use super::*;

#[async_trait]
impl AssetRepository for SqlxAuthRepositories {
    async fn create_asset(&self, input: NewAssetInput) -> AppAssetResult<AssetSummary> {
        let row = sqlx::query(
            r#"
            INSERT INTO data_assets (
                id, owner_user_id, title, slug, description, category, tags, visibility, status, created_at, updated_at
            ) VALUES ($1, $2, $3, $4, $5, $6, $7, 'private', 'draft', NOW(), NOW())
            RETURNING *
            "#,
        )
        .bind(Uuid::now_v7())
        .bind(input.owner_user_id)
        .bind(input.title)
        .bind(input.slug)
        .bind(input.description)
        .bind(input.category)
        .bind(sqlx::types::Json(input.tags))
        .fetch_one(&self.pool)
        .await
        .map_err(map_asset_error)?;
        row_to_asset_summary(&row)
    }

    async fn list_assets_by_owner(&self, owner_user_id: Uuid) -> AppAssetResult<Vec<AssetSummary>> {
        let rows = sqlx::query(
            "SELECT * FROM data_assets WHERE owner_user_id=$1 AND deleted_at IS NULL ORDER BY created_at DESC",
        )
        .bind(owner_user_id)
        .fetch_all(&self.pool)
        .await
        .map_err(map_asset_error)?;
        rows.iter().map(row_to_asset_summary).collect()
    }

    async fn get_asset_by_owner(
        &self,
        owner_user_id: Uuid,
        asset_id: Uuid,
    ) -> AppAssetResult<Option<AssetSummary>> {
        let row = sqlx::query(
            "SELECT * FROM data_assets WHERE id=$1 AND owner_user_id=$2 AND deleted_at IS NULL LIMIT 1",
        )
        .bind(asset_id)
        .bind(owner_user_id)
        .fetch_optional(&self.pool)
        .await
        .map_err(map_asset_error)?;
        row.as_ref().map(row_to_asset_summary).transpose()
    }

    async fn get_asset_by_slug_public(
        &self,
        slug: &str,
    ) -> AppAssetResult<Option<PublicAssetSummary>> {
        let row = sqlx::query(
            r#"
            SELECT
                a.id, a.slug, a.title, a.description, a.category, a.tags,
                v.version_no,
                a.approved_at AS approved_at,
                qp.overall_score::double precision AS quality_overall_score
            FROM data_assets a
            LEFT JOIN data_asset_versions v ON v.id = a.current_version_id
            LEFT JOIN data_quality_profiles qp ON qp.asset_id = a.id AND qp.version_id = v.id
            WHERE a.slug = $1
              AND a.status = 'approved'
              AND a.visibility = 'public'
            LIMIT 1
            "#,
        )
        .bind(slug)
        .fetch_optional(&self.pool)
        .await
        .map_err(map_asset_error)?;
        row.as_ref().map(row_to_public_asset_summary).transpose()
    }

    async fn update_asset(
        &self,
        owner_user_id: Uuid,
        asset_id: Uuid,
        title: Option<String>,
        description: Option<String>,
        category: Option<String>,
        tags: Option<Vec<String>>,
    ) -> AppAssetResult<Option<AssetSummary>> {
        let row = sqlx::query(
            r#"
            UPDATE data_assets
            SET
                title = COALESCE($3, title),
                description = COALESCE($4, description),
                category = COALESCE($5, category),
                tags = COALESCE($6, tags),
                updated_at = NOW()
            WHERE id = $1 AND owner_user_id = $2 AND deleted_at IS NULL
            RETURNING *
            "#,
        )
        .bind(asset_id)
        .bind(owner_user_id)
        .bind(title)
        .bind(description)
        .bind(category)
        .bind(tags.map(sqlx::types::Json))
        .fetch_optional(&self.pool)
        .await
        .map_err(map_asset_error)?;
        row.as_ref().map(row_to_asset_summary).transpose()
    }

    async fn create_version(
        &self,
        input: NewAssetVersionInput,
    ) -> AppAssetResult<AssetVersionSummary> {
        let mut tx = self.pool.begin().await.map_err(map_asset_error)?;
        let version_no: i32 = sqlx::query_scalar(
            "SELECT COALESCE(MAX(version_no), 0) + 1 FROM data_asset_versions WHERE asset_id = $1",
        )
        .bind(input.asset_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(map_asset_error)?;

        let row = sqlx::query(
            r#"
            INSERT INTO data_asset_versions (
                id, asset_id, version_no, version_label, status, created_by, created_at, updated_at
            ) VALUES ($1, $2, $3, $4, 'draft', $5, NOW(), NOW())
            RETURNING *
            "#,
        )
        .bind(Uuid::now_v7())
        .bind(input.asset_id)
        .bind(version_no)
        .bind(input.version_label)
        .bind(input.created_by)
        .fetch_one(&mut *tx)
        .await
        .map_err(map_asset_error)?;

        sqlx::query(
            "UPDATE data_assets SET current_version_id = $2, status='uploading', updated_at=NOW() WHERE id = $1",
        )
        .bind(input.asset_id)
        .bind(row.try_get::<Uuid, _>("id").map_err(|_| AppAssetError::Internal)?)
        .execute(&mut *tx)
        .await
        .map_err(map_asset_error)?;

        tx.commit().await.map_err(map_asset_error)?;
        row_to_version_summary(&row)
    }

    async fn list_versions(
        &self,
        owner_user_id: Uuid,
        asset_id: Uuid,
    ) -> AppAssetResult<Vec<AssetVersionSummary>> {
        let rows = sqlx::query(
            r#"
            SELECT v.*
            FROM data_asset_versions v
            JOIN data_assets a ON a.id = v.asset_id
            WHERE v.asset_id = $1 AND a.owner_user_id = $2 AND a.deleted_at IS NULL
            ORDER BY v.version_no DESC
            "#,
        )
        .bind(asset_id)
        .bind(owner_user_id)
        .fetch_all(&self.pool)
        .await
        .map_err(map_asset_error)?;
        rows.iter().map(row_to_version_summary).collect()
    }

    async fn get_version(
        &self,
        owner_user_id: Uuid,
        asset_id: Uuid,
        version_id: Uuid,
    ) -> AppAssetResult<Option<AssetVersionSummary>> {
        let row = sqlx::query(
            r#"
            SELECT v.*
            FROM data_asset_versions v
            JOIN data_assets a ON a.id = v.asset_id
            WHERE v.id = $1 AND v.asset_id = $2 AND a.owner_user_id = $3 AND a.deleted_at IS NULL
            LIMIT 1
            "#,
        )
        .bind(version_id)
        .bind(asset_id)
        .bind(owner_user_id)
        .fetch_optional(&self.pool)
        .await
        .map_err(map_asset_error)?;
        row.as_ref().map(row_to_version_summary).transpose()
    }

    async fn create_file_for_upload(
        &self,
        input: NewAssetFileInput,
    ) -> AppAssetResult<AssetFileSummary> {
        let row = sqlx::query(
            r#"
            INSERT INTO data_asset_files (
                id, asset_id, version_id, owner_user_id,
                original_filename, safe_filename, file_ext, declared_mime, file_role,
                minio_bucket, minio_object_key, upload_status, ingestion_status, created_at
            ) VALUES (
                $1, $2, $3, $4,
                $5, $6, $7, $8, $9,
                $10, $11, 'pending', 'not_started', NOW()
            )
            RETURNING *
            "#,
        )
        .bind(input.file_id)
        .bind(input.asset_id)
        .bind(input.version_id)
        .bind(input.owner_user_id)
        .bind(input.original_filename)
        .bind(input.safe_filename)
        .bind(input.file_ext)
        .bind(input.declared_mime)
        .bind(input.file_role)
        .bind(input.minio_bucket)
        .bind(input.minio_object_key)
        .fetch_one(&self.pool)
        .await
        .map_err(map_asset_error)?;
        row_to_file_summary(&row)
    }

    async fn get_file_by_owner(
        &self,
        owner_user_id: Uuid,
        asset_id: Uuid,
        version_id: Uuid,
        file_id: Uuid,
    ) -> AppAssetResult<Option<AssetFileSummary>> {
        let row = sqlx::query(
            r#"
            SELECT f.*
            FROM data_asset_files f
            JOIN data_assets a ON a.id = f.asset_id
            WHERE f.id=$1 AND f.asset_id=$2 AND f.version_id=$3
              AND a.owner_user_id=$4 AND a.deleted_at IS NULL
            LIMIT 1
            "#,
        )
        .bind(file_id)
        .bind(asset_id)
        .bind(version_id)
        .bind(owner_user_id)
        .fetch_optional(&self.pool)
        .await
        .map_err(map_asset_error)?;
        row.as_ref().map(row_to_file_summary).transpose()
    }

    async fn complete_file(
        &self,
        owner_user_id: Uuid,
        input: CompleteAssetFileInput,
    ) -> AppAssetResult<Option<AssetFileSummary>> {
        let mut tx = self.pool.begin().await.map_err(map_asset_error)?;
        let row = sqlx::query(
            r#"
            UPDATE data_asset_files f
            SET
                minio_etag = COALESCE($2, f.minio_etag),
                size_bytes = $3,
                sha256 = $4,
                blake3 = $5,
                detected_mime = COALESCE($6, f.detected_mime),
                detected_format = COALESCE($7, f.detected_format),
                upload_status = 'completed',
                uploaded_at = COALESCE(f.uploaded_at, NOW()),
                completed_at = COALESCE(f.completed_at, NOW())
            FROM data_assets a
            WHERE f.id = $1
              AND a.id = f.asset_id
              AND a.owner_user_id = $8
            RETURNING f.*
            "#,
        )
        .bind(input.file_id)
        .bind(input.etag)
        .bind(input.size_bytes)
        .bind(input.sha256)
        .bind(input.blake3)
        .bind(input.detected_mime)
        .bind(input.detected_format)
        .bind(owner_user_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(map_asset_error)?;
        let file = row.as_ref().map(row_to_file_summary).transpose()?;
        if let Some(updated) = &file {
            let subject = format!("hermes.{}.file.uploaded.v1", self.nats_environment);
            let payload = serde_json::to_value(domain_assets::DataAssetFileUploadedV1 {
                file_id: updated.id,
                asset_id: updated.asset_id,
                version_id: updated.version_id,
                owner_user_id: updated.owner_user_id,
                minio_bucket: updated.minio_bucket.clone(),
                minio_object_key: updated.minio_object_key.clone(),
                minio_etag: updated.minio_etag.clone(),
                sha256: updated.sha256.clone(),
            })
            .unwrap_or_default();
            sqlx::query(
                r#"
                INSERT INTO outbox_events (
                    id, event_type, event_version, subject, aggregate_type, aggregate_id, actor_user_id,
                    payload, metadata, status, max_attempts, next_attempt_at, occurred_at, created_at, updated_at
                )
                VALUES (
                    $1, 'DataAssetFileUploaded', 1, $2, 'data_asset', $3, $4,
                    $5, '{}'::jsonb, 'pending', 10, NOW(), NOW(), NOW(), NOW()
                )
                "#,
            )
            .bind(Uuid::now_v7())
            .bind(subject)
            .bind(updated.asset_id)
            .bind(updated.owner_user_id)
            .bind(payload)
            .execute(&mut *tx)
            .await
            .map_err(map_asset_error)?;
        }
        tx.commit().await.map_err(map_asset_error)?;
        Ok(file)
    }

    async fn list_files(
        &self,
        owner_user_id: Uuid,
        asset_id: Uuid,
        version_id: Uuid,
    ) -> AppAssetResult<Vec<AssetFileSummary>> {
        let rows = sqlx::query(
            r#"
            SELECT f.*
            FROM data_asset_files f
            JOIN data_assets a ON a.id = f.asset_id
            WHERE f.asset_id=$1 AND f.version_id=$2
              AND a.owner_user_id=$3 AND a.deleted_at IS NULL
            ORDER BY f.created_at DESC
            "#,
        )
        .bind(asset_id)
        .bind(version_id)
        .bind(owner_user_id)
        .fetch_all(&self.pool)
        .await
        .map_err(map_asset_error)?;
        rows.iter().map(row_to_file_summary).collect()
    }

    async fn list_ingestion_jobs(
        &self,
        owner_user_id: Uuid,
        asset_id: Uuid,
        version_id: Uuid,
    ) -> AppAssetResult<Vec<IngestionJobSummary>> {
        let rows = sqlx::query(
            r#"
            SELECT j.*
            FROM data_ingestion_jobs j
            JOIN data_assets a ON a.id = j.asset_id
            WHERE j.asset_id=$1 AND j.version_id=$2
              AND a.owner_user_id=$3 AND a.deleted_at IS NULL
            ORDER BY j.created_at DESC
            "#,
        )
        .bind(asset_id)
        .bind(version_id)
        .bind(owner_user_id)
        .fetch_all(&self.pool)
        .await
        .map_err(map_asset_error)?;
        rows.iter().map(row_to_job_summary).collect()
    }

    async fn list_tables(
        &self,
        owner_user_id: Uuid,
        asset_id: Uuid,
        version_id: Uuid,
    ) -> AppAssetResult<Vec<TableSummary>> {
        let rows = sqlx::query(
            r#"
            SELECT t.*
            FROM data_asset_tables t
            JOIN data_assets a ON a.id = t.asset_id
            WHERE t.asset_id=$1 AND t.version_id=$2
              AND a.owner_user_id=$3 AND a.deleted_at IS NULL
            ORDER BY t.table_name ASC
            "#,
        )
        .bind(asset_id)
        .bind(version_id)
        .bind(owner_user_id)
        .fetch_all(&self.pool)
        .await
        .map_err(map_asset_error)?;
        rows.iter().map(row_to_table_summary).collect()
    }

    async fn get_table(
        &self,
        owner_user_id: Uuid,
        asset_id: Uuid,
        version_id: Uuid,
        table_id: Uuid,
    ) -> AppAssetResult<Option<TableSummary>> {
        let row = sqlx::query(
            r#"
            SELECT t.*
            FROM data_asset_tables t
            JOIN data_assets a ON a.id = t.asset_id
            WHERE t.id=$1 AND t.asset_id=$2 AND t.version_id=$3
              AND a.owner_user_id=$4 AND a.deleted_at IS NULL
            LIMIT 1
            "#,
        )
        .bind(table_id)
        .bind(asset_id)
        .bind(version_id)
        .bind(owner_user_id)
        .fetch_optional(&self.pool)
        .await
        .map_err(map_asset_error)?;
        row.as_ref().map(row_to_table_summary).transpose()
    }

    async fn get_quality_profile(
        &self,
        owner_user_id: Uuid,
        asset_id: Uuid,
        version_id: Uuid,
    ) -> AppAssetResult<Option<QualityProfileSummary>> {
        let row = sqlx::query(
            r#"
            SELECT
                qp.id,
                qp.table_id,
                qp.row_count,
                qp.column_count,
                qp.file_count,
                qp.parquet_size_bytes,
                qp.raw_size_bytes,
                qp.completeness_score::double precision AS completeness_score,
                qp.uniqueness_score::double precision AS uniqueness_score,
                qp.validity_score::double precision AS validity_score,
                qp.consistency_score::double precision AS consistency_score,
                qp.overall_score::double precision AS overall_score,
                qp.profile_json,
                qp.generated_at
            FROM data_quality_profiles qp
            JOIN data_assets a ON a.id = qp.asset_id
            WHERE qp.asset_id=$1 AND qp.version_id=$2
              AND a.owner_user_id=$3 AND a.deleted_at IS NULL
            ORDER BY qp.generated_at DESC
            LIMIT 1
            "#,
        )
        .bind(asset_id)
        .bind(version_id)
        .bind(owner_user_id)
        .fetch_optional(&self.pool)
        .await
        .map_err(map_asset_error)?;
        row.as_ref().map(row_to_profile_summary).transpose()
    }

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

    async fn get_review_record_admin(
        &self,
        asset_id: Uuid,
        version_id: Uuid,
    ) -> AppAssetResult<Option<AdminReviewRecordSummary>> {
        let row = sqlx::query(
            r#"
            SELECT
                rr.id,
                rr.asset_id,
                rr.asset_version_id AS version_id,
                COALESCE(rr.reviewer_id, rr.submitted_by) AS reviewer_user_id,
                rr.status AS review_status,
                rr.decision_reason AS review_comment,
                rr.decision_reason AS rejection_reason,
                rr.submitted_at,
                rr.decided_at AS reviewed_at,
                rr.created_at,
                rr.review_round,
                a.review_version
            FROM asset_review_requests rr
            JOIN data_assets a ON a.id = rr.asset_id
            WHERE rr.asset_id = $1 AND rr.asset_version_id = $2
            ORDER BY rr.created_at DESC
            LIMIT 1
            "#,
        )
        .bind(asset_id)
        .bind(version_id)
        .fetch_optional(&self.pool)
        .await
        .map_err(map_asset_error)?;
        row.as_ref().map(row_to_admin_review_summary).transpose()
    }

    async fn get_review_record_admin_by_request_id(
        &self,
        review_request_id: Uuid,
    ) -> AppAssetResult<Option<AdminReviewRecordSummary>> {
        let row = sqlx::query(
            r#"
            SELECT
                rr.id,
                rr.asset_id,
                rr.asset_version_id AS version_id,
                COALESCE(rr.reviewer_id, rr.submitted_by) AS reviewer_user_id,
                rr.status AS review_status,
                rr.decision_reason AS review_comment,
                rr.decision_reason AS rejection_reason,
                rr.submitted_at,
                rr.decided_at AS reviewed_at,
                rr.created_at,
                rr.review_round,
                a.review_version
            FROM asset_review_requests rr
            JOIN data_assets a ON a.id = rr.asset_id
            WHERE rr.id = $1
            LIMIT 1
            "#,
        )
        .bind(review_request_id)
        .fetch_optional(&self.pool)
        .await
        .map_err(map_asset_error)?;
        row.as_ref().map(row_to_admin_review_summary).transpose()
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
                RETURNING id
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
            .fetch_optional(&mut *tx)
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
                RETURNING id
                "#,
            )
            .bind(Uuid::now_v7())
            .bind(reviewer_user_id)
            .bind(review_request_id)
            .bind(request_id.clone())
            .bind(correlation_id.clone())
            .bind(audit_payload)
            .bind(event_hash)
            .fetch_optional(&mut *tx)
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

            // Phase 9 chain pipeline trigger: publish canonical version-published event.
            let chain_subject = format!(
                "hermes.{}.asset.version.published.v1",
                self.nats_environment
            );
            sqlx::query(
                r#"
                INSERT INTO outbox_events (
                    id, event_type, event_version, subject, aggregate_type, aggregate_id, actor_user_id,
                    correlation_id, causation_id, payload, metadata, status, max_attempts, next_attempt_at, occurred_at, created_at, updated_at
                )
                VALUES (
                    $1, 'asset.version.published.v1', 1, $2, 'data_asset_version', $3, $4,
                    $5, $6, $7, '{}'::jsonb, 'pending', 10, NOW(), NOW(), NOW(), NOW()
                )
                "#,
            )
            .bind(Uuid::now_v7())
            .bind(chain_subject)
            .bind(version_id)
            .bind(reviewer_user_id)
            .bind(correlation_id.clone())
            .bind(optional_uuid_from_string(&request_id))
            .bind(serde_json::json!({
                "asset_id": asset_id,
                "version_id": version_id,
                "review_request_id": review_request_id,
                "status": "published"
            }))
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
                RETURNING id
                "#,
            )
            .bind(Uuid::now_v7())
            .bind(reviewer_user_id)
            .bind(asset_id)
            .bind(request_id.clone())
            .bind(correlation_id.clone())
            .bind(payload)
            .bind(audit_hash)
            .fetch_optional(&mut *tx)
            .await
            .map_err(map_asset_error)?;
        }
        tx.commit().await.map_err(map_asset_error)?;
        Ok(out)
    }

    async fn list_public_assets(&self) -> AppAssetResult<Vec<PublicAssetSummary>> {
        let rows = sqlx::query(
            r#"
            SELECT
                a.id, a.slug, a.title, a.description, a.category, a.tags,
                v.version_no,
                a.approved_at AS approved_at,
                qp.overall_score::double precision AS quality_overall_score
            FROM data_assets a
            LEFT JOIN data_asset_versions v ON v.id = a.current_version_id
            LEFT JOIN data_quality_profiles qp ON qp.asset_id = a.id AND qp.version_id = v.id
            WHERE a.status = 'approved'
              AND a.visibility = 'public'
            ORDER BY a.created_at DESC
            "#,
        )
        .fetch_all(&self.pool)
        .await
        .map_err(map_asset_error)?;
        rows.iter().map(row_to_public_asset_summary).collect()
    }

    async fn get_public_quality_summary(
        &self,
        slug: &str,
    ) -> AppAssetResult<Option<QualityProfileSummary>> {
        let row = sqlx::query(
            r#"
            SELECT
                qp.id,
                qp.table_id,
                qp.row_count,
                qp.column_count,
                qp.file_count,
                qp.parquet_size_bytes,
                qp.raw_size_bytes,
                qp.completeness_score::double precision AS completeness_score,
                qp.uniqueness_score::double precision AS uniqueness_score,
                qp.validity_score::double precision AS validity_score,
                qp.consistency_score::double precision AS consistency_score,
                qp.overall_score::double precision AS overall_score,
                qp.profile_json,
                qp.generated_at
            FROM data_quality_profiles qp
            JOIN data_assets a ON a.id = qp.asset_id
            JOIN data_asset_versions v ON v.id = a.current_version_id
            WHERE a.slug = $1 AND a.status='approved' AND a.visibility='public' AND qp.version_id=v.id
            ORDER BY qp.generated_at DESC
            LIMIT 1
            "#,
        )
        .bind(slug)
        .fetch_optional(&self.pool)
        .await
        .map_err(map_asset_error)?;
        row.as_ref().map(row_to_profile_summary).transpose()
    }

    async fn get_public_schema_summary(
        &self,
        slug: &str,
    ) -> AppAssetResult<Option<Vec<TableSummary>>> {
        let rows = sqlx::query(
            r#"
            SELECT t.*
            FROM data_asset_tables t
            JOIN data_assets a ON a.id = t.asset_id
            WHERE a.slug = $1 AND a.status='approved' AND a.visibility='public'
              AND t.version_id = a.current_version_id
            ORDER BY t.table_name ASC
            "#,
        )
        .bind(slug)
        .fetch_all(&self.pool)
        .await
        .map_err(map_asset_error)?;

        if rows.is_empty() {
            return Ok(None);
        }
        let mut out = Vec::with_capacity(rows.len());
        for row in &rows {
            out.push(row_to_table_summary(row)?);
        }
        Ok(Some(out))
    }

    async fn create_listing(
        &self,
        seller_user_id: Uuid,
        req: CreateListingRequest,
        idempotency_key: Option<String>,
        request_id: Option<String>,
        correlation_id: Option<String>,
    ) -> AppAssetResult<ListingSummary> {
        let idempotency_key = normalize_optional_non_empty(idempotency_key);
        if let Some(ref idem) = idempotency_key
            && let Some(row) = sqlx::query(
                "SELECT * FROM listings WHERE seller_id=$1 AND idempotency_key=$2 LIMIT 1",
            )
            .bind(seller_user_id)
            .bind(idem)
            .fetch_optional(&self.pool)
            .await
            .map_err(map_asset_error)?
        {
            return row_to_listing_summary(&row);
        }

        let request_id = normalize_optional_non_empty(request_id);
        let correlation_id =
            normalize_optional_non_empty(correlation_id).or_else(|| request_id.clone());
        let mut tx = self.pool.begin().await.map_err(map_asset_error)?;

        let asset_row = sqlx::query(
            r#"
            SELECT id, owner_user_id, status
            FROM data_assets
            WHERE id = $1 AND deleted_at IS NULL
            FOR UPDATE
            "#,
        )
        .bind(req.asset_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(map_asset_error)?
        .ok_or(AppAssetError::NotFound)?;
        let owner_user_id: Uuid = asset_row
            .try_get("owner_user_id")
            .map_err(|_| AppAssetError::Internal)?;
        if owner_user_id != seller_user_id {
            return Err(AppAssetError::Forbidden);
        }
        let asset_status: String = asset_row
            .try_get("status")
            .map_err(|_| AppAssetError::Internal)?;
        if asset_status != "approved" {
            return Err(AppAssetError::Unprocessable(
                "asset must be approved before listing".to_string(),
            ));
        }

        let version_row = sqlx::query(
            r#"
            SELECT id, status, content_fingerprint, schema_fingerprint, row_count, table_count
            FROM data_asset_versions
            WHERE id = $1 AND asset_id = $2
            LIMIT 1
            "#,
        )
        .bind(req.asset_version_id)
        .bind(req.asset_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(map_asset_error)?
        .ok_or(AppAssetError::NotFound)?;
        let version_status: String = version_row
            .try_get("status")
            .map_err(|_| AppAssetError::Internal)?;
        if version_status != "approved" {
            return Err(AppAssetError::Unprocessable(
                "asset version must be approved before listing".to_string(),
            ));
        }
        let version_content_hash: Option<String> = version_row
            .try_get("content_fingerprint")
            .map_err(|_| AppAssetError::Internal)?;
        let version_metadata_hash: Option<String> = version_row
            .try_get("schema_fingerprint")
            .map_err(|_| AppAssetError::Internal)?;
        let row_count: Option<i64> = version_row
            .try_get("row_count")
            .map_err(|_| AppAssetError::Internal)?;
        let field_count: Option<i32> = version_row
            .try_get("table_count")
            .map_err(|_| AppAssetError::Internal)?;

        let review_hashes = sqlx::query(
            r#"
            SELECT content_hash, metadata_hash, quality_report_hash
            FROM asset_review_requests
            WHERE asset_id = $1
              AND asset_version_id = $2
              AND status = 'approved'
            ORDER BY decided_at DESC NULLS LAST, created_at DESC
            LIMIT 1
            "#,
        )
        .bind(req.asset_id)
        .bind(req.asset_version_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(map_asset_error)?;

        let content_hash = review_hashes
            .as_ref()
            .and_then(|r| {
                r.try_get::<Option<String>, _>("content_hash")
                    .ok()
                    .flatten()
            })
            .or(version_content_hash)
            .ok_or(AppAssetError::Unprocessable(
                "asset version content hash is missing".to_string(),
            ))?;
        let metadata_hash = review_hashes
            .as_ref()
            .and_then(|r| {
                r.try_get::<Option<String>, _>("metadata_hash")
                    .ok()
                    .flatten()
            })
            .or(version_metadata_hash);
        let quality_report_hash = review_hashes.as_ref().and_then(|r| {
            r.try_get::<Option<String>, _>("quality_report_hash")
                .ok()
                .flatten()
        });

        let quality_score: Option<f64> = sqlx::query_scalar(
            r#"
            SELECT qp.overall_score::double precision
            FROM data_quality_profiles qp
            WHERE qp.asset_id = $1
              AND qp.version_id = $2
            ORDER BY qp.generated_at DESC
            LIMIT 1
            "#,
        )
        .bind(req.asset_id)
        .bind(req.asset_version_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(map_asset_error)?;

        let data_format: Option<String> = sqlx::query_scalar(
            r#"
            SELECT detected_format
            FROM data_asset_files
            WHERE asset_id = $1
              AND version_id = $2
              AND detected_format IS NOT NULL
            ORDER BY completed_at DESC NULLS LAST, created_at DESC
            LIMIT 1
            "#,
        )
        .bind(req.asset_id)
        .bind(req.asset_version_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(map_asset_error)?;

        let listing_id = Uuid::now_v7();
        let listing_row = sqlx::query(
            r#"
            INSERT INTO listings (
                id, seller_id, asset_id, asset_version_id, title, slug, summary, description,
                visibility, status, cover_object_key, category_id, tags, quality_score, data_format,
                row_count, field_count, sample_available, content_hash, metadata_hash, quality_report_hash,
                idempotency_key, created_by, created_at, updated_at
            ) VALUES (
                $1, $2, $3, $4, $5, $6, $7, $8,
                $9::listing_visibility, 'draft', $10, $11, $12, $13, $14,
                $15, $16, false, $17, $18, $19,
                $20, $21, NOW(), NOW()
            )
            RETURNING *
            "#,
        )
        .bind(listing_id)
        .bind(seller_user_id)
        .bind(req.asset_id)
        .bind(req.asset_version_id)
        .bind(req.title.trim())
        .bind(req.slug.trim())
        .bind(req.summary.trim())
        .bind(req.description.as_deref().map(str::trim))
        .bind(listing_visibility_as_str(&req.visibility))
        .bind(req.cover_object_key.as_deref().map(str::trim))
        .bind(req.category_id)
        .bind(&req.tags)
        .bind(quality_score)
        .bind(data_format)
        .bind(row_count)
        .bind(field_count)
        .bind(content_hash.clone())
        .bind(metadata_hash.clone())
        .bind(quality_report_hash.clone())
        .bind(idempotency_key)
        .bind(seller_user_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(map_asset_error)?;

        let event_hash = format!(
            "{:x}",
            Sha256::digest(
                format!(
                    "{listing_id}:{seller_user_id}:listing.created:{:?}",
                    request_id
                )
                .as_bytes()
            )
        );
        sqlx::query(
            r#"
            INSERT INTO listing_events (
                id, listing_id, sales_plan_id, actor_id, actor_role, action, from_status, to_status,
                comment, metadata, event_hash, request_id, correlation_id, created_at
            ) VALUES (
                $1, $2, NULL, $3, 'seller', 'listing.created', NULL, 'draft',
                NULL, '{}'::jsonb, $4, $5, $6, NOW()
            )
            "#,
        )
        .bind(Uuid::now_v7())
        .bind(listing_id)
        .bind(seller_user_id)
        .bind(event_hash.clone())
        .bind(optional_uuid_from_string(&request_id))
        .bind(optional_uuid_from_string(&correlation_id))
        .execute(&mut *tx)
        .await
        .map_err(map_asset_error)?;

        let audit_payload = serde_json::json!({
            "listing_id": listing_id,
            "sales_plan_id": serde_json::Value::Null,
            "sales_plan_version_id": serde_json::Value::Null,
            "asset_id": req.asset_id,
            "asset_version_id": req.asset_version_id,
            "from_status": serde_json::Value::Null,
            "to_status": "draft",
            "price_amount": serde_json::Value::Null,
            "currency": serde_json::Value::Null,
            "billing_model": serde_json::Value::Null,
            "license_scope": serde_json::Value::Null,
            "delivery_mode": serde_json::Value::Null,
            "request_id": request_id,
            "correlation_id": correlation_id,
        });
        let audit_hash = format!(
            "{:x}",
            Sha256::digest(
                format!(
                    "{listing_id}:{seller_user_id}:listing.created.audit:{:?}",
                    request_id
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
                $1, $2, 'seller', 'listing.created', 'listing', $3,
                $4, $5, $6, $7, NOW()
            )
            "#,
        )
        .bind(Uuid::now_v7())
        .bind(seller_user_id)
        .bind(listing_id)
        .bind(request_id.clone())
        .bind(correlation_id.clone())
        .bind(audit_payload)
        .bind(audit_hash)
        .execute(&mut *tx)
        .await
        .map_err(map_asset_error)?;

        let outbox_payload = serde_json::json!({
            "event_id": Uuid::now_v7(),
            "event_type": "listing.created.v1",
            "schema_version": 1,
            "aggregate_type": "listing",
            "aggregate_id": listing_id,
            "actor_id": seller_user_id,
            "correlation_id": correlation_id,
            "causation_id": request_id,
            "occurred_at": OffsetDateTime::now_utc(),
            "payload": {
                "listing_id": listing_id,
                "seller_id": seller_user_id,
                "asset_id": req.asset_id,
                "asset_version_id": req.asset_version_id,
                "status": "draft",
                "visibility": listing_visibility_as_str(&req.visibility),
            }
        });
        let subject = format!("hermes.{}.listing.created.v1", self.nats_environment);
        sqlx::query(
            r#"
            INSERT INTO outbox_events (
                id, event_type, event_version, subject, aggregate_type, aggregate_id, actor_user_id,
                correlation_id, causation_id, payload, metadata, status, max_attempts, next_attempt_at, occurred_at, created_at, updated_at
            ) VALUES (
                $1, 'listing.created.v1', 1, $2, 'listing', $3, $4,
                $5, $6, $7, '{}'::jsonb, 'pending', 10, NOW(), NOW(), NOW(), NOW()
            )
            "#,
        )
        .bind(Uuid::now_v7())
        .bind(subject)
        .bind(listing_id)
        .bind(seller_user_id)
        .bind(correlation_id)
        .bind(optional_uuid_from_string(&request_id))
        .bind(outbox_payload)
        .execute(&mut *tx)
        .await
        .map_err(map_asset_error)?;

        tx.commit().await.map_err(map_asset_error)?;
        row_to_listing_summary(&listing_row)
    }

    async fn update_listing(
        &self,
        seller_user_id: Uuid,
        listing_id: Uuid,
        req: UpdateListingRequest,
        request_id: Option<String>,
        correlation_id: Option<String>,
    ) -> AppAssetResult<Option<ListingSummary>> {
        let request_id = normalize_optional_non_empty(request_id);
        let correlation_id =
            normalize_optional_non_empty(correlation_id).or_else(|| request_id.clone());
        let mut tx = self.pool.begin().await.map_err(map_asset_error)?;

        let current = sqlx::query("SELECT * FROM listings WHERE id = $1 FOR UPDATE")
            .bind(listing_id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(map_asset_error)?;
        let Some(current) = current else {
            tx.commit().await.map_err(map_asset_error)?;
            return Ok(None);
        };
        let seller_id: Uuid = current
            .try_get("seller_id")
            .map_err(|_| AppAssetError::Internal)?;
        if seller_id != seller_user_id {
            return Err(AppAssetError::Forbidden);
        }
        let from_status: ListingStatus = current
            .try_get("status")
            .map_err(|_| AppAssetError::Internal)?;
        if from_status == ListingStatus::Archived {
            return Err(AppAssetError::Unprocessable(
                "archived listing cannot be updated".to_string(),
            ));
        }

        let updated = sqlx::query(
            r#"
            UPDATE listings
            SET title = COALESCE($2, title),
                summary = COALESCE($3, summary),
                description = COALESCE($4, description),
                visibility = COALESCE($5::listing_visibility, visibility),
                category_id = COALESCE($6, category_id),
                tags = COALESCE($7, tags),
                cover_object_key = COALESCE($8, cover_object_key),
                updated_by = $9,
                updated_at = NOW(),
                version = version + 1
            WHERE id = $1
            RETURNING *
            "#,
        )
        .bind(listing_id)
        .bind(req.title.as_deref().map(str::trim))
        .bind(req.summary.as_deref().map(str::trim))
        .bind(req.description.as_deref().map(str::trim))
        .bind(
            req.visibility
                .map(|v: ListingVisibility| listing_visibility_as_str(&v)),
        )
        .bind(req.category_id)
        .bind(req.tags)
        .bind(req.cover_object_key.as_deref().map(str::trim))
        .bind(seller_user_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(map_asset_error)?;

        let listing = row_to_listing_summary(&updated)?;
        let event_hash = format!(
            "{:x}",
            Sha256::digest(
                format!(
                    "{listing_id}:{seller_user_id}:listing.updated:{:?}",
                    request_id
                )
                .as_bytes()
            )
        );
        sqlx::query(
            r#"
            INSERT INTO listing_events (
                id, listing_id, sales_plan_id, actor_id, actor_role, action, from_status, to_status,
                comment, metadata, event_hash, request_id, correlation_id, created_at
            ) VALUES (
                $1, $2, NULL, $3, 'seller', 'listing.updated', $4, $5,
                NULL, '{}'::jsonb, $6, $7, $8, NOW()
            )
            "#,
        )
        .bind(Uuid::now_v7())
        .bind(listing_id)
        .bind(seller_user_id)
        .bind(listing_status_as_str(&from_status))
        .bind(listing_status_as_str(&listing.status.clone()))
        .bind(event_hash.clone())
        .bind(optional_uuid_from_string(&request_id))
        .bind(optional_uuid_from_string(&correlation_id))
        .execute(&mut *tx)
        .await
        .map_err(map_asset_error)?;

        let audit_payload = serde_json::json!({
            "listing_id": listing_id,
            "sales_plan_id": serde_json::Value::Null,
            "sales_plan_version_id": serde_json::Value::Null,
            "asset_id": listing.asset_id,
            "asset_version_id": listing.asset_version_id,
            "from_status": listing_status_as_str(&from_status),
            "to_status": listing_status_as_str(&listing.status.clone()),
            "price_amount": serde_json::Value::Null,
            "currency": serde_json::Value::Null,
            "billing_model": serde_json::Value::Null,
            "license_scope": serde_json::Value::Null,
            "delivery_mode": serde_json::Value::Null,
            "request_id": request_id,
            "correlation_id": correlation_id,
        });
        let audit_hash = format!(
            "{:x}",
            Sha256::digest(
                format!(
                    "{listing_id}:{seller_user_id}:listing.updated.audit:{:?}",
                    request_id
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
                $1, $2, 'seller', 'listing.updated', 'listing', $3,
                $4, $5, $6, $7, NOW()
            )
            "#,
        )
        .bind(Uuid::now_v7())
        .bind(seller_user_id)
        .bind(listing_id)
        .bind(request_id.clone())
        .bind(correlation_id.clone())
        .bind(audit_payload)
        .bind(audit_hash)
        .execute(&mut *tx)
        .await
        .map_err(map_asset_error)?;

        let outbox_payload = serde_json::json!({
            "event_id": Uuid::now_v7(),
            "event_type": "listing.updated.v1",
            "schema_version": 1,
            "aggregate_type": "listing",
            "aggregate_id": listing.id,
            "actor_id": seller_user_id,
            "correlation_id": correlation_id,
            "causation_id": request_id,
            "occurred_at": OffsetDateTime::now_utc(),
            "payload": {
                "listing_id": listing.id,
                "seller_id": listing.seller_id,
                "asset_id": listing.asset_id,
                "asset_version_id": listing.asset_version_id,
                "status": listing_status_as_str(&listing.status.clone()),
                "visibility": listing_visibility_as_str(&listing.visibility.clone()),
            }
        });
        sqlx::query(
            r#"
            INSERT INTO outbox_events (
                id, event_type, event_version, subject, aggregate_type, aggregate_id, actor_user_id,
                correlation_id, causation_id, payload, metadata, status, max_attempts, next_attempt_at, occurred_at, created_at, updated_at
            ) VALUES (
                $1, 'listing.updated.v1', 1, $2, 'listing', $3, $4,
                $5, $6, $7, '{}'::jsonb, 'pending', 10, NOW(), NOW(), NOW(), NOW()
            )
            "#,
        )
        .bind(Uuid::now_v7())
        .bind(format!("hermes.{}.listing.updated.v1", self.nats_environment))
        .bind(listing.id)
        .bind(seller_user_id)
        .bind(correlation_id)
        .bind(optional_uuid_from_string(&request_id))
        .bind(outbox_payload)
        .execute(&mut *tx)
        .await
        .map_err(map_asset_error)?;

        tx.commit().await.map_err(map_asset_error)?;
        Ok(Some(listing))
    }

    async fn get_listing_for_seller(
        &self,
        seller_user_id: Uuid,
        listing_id: Uuid,
    ) -> AppAssetResult<Option<ListingSummary>> {
        let row = sqlx::query("SELECT * FROM listings WHERE id = $1 AND seller_id = $2 LIMIT 1")
            .bind(listing_id)
            .bind(seller_user_id)
            .fetch_optional(&self.pool)
            .await
            .map_err(map_asset_error)?;
        row.as_ref().map(row_to_listing_summary).transpose()
    }

    async fn list_listings_for_seller(
        &self,
        filter: ListListingsFilter,
    ) -> AppAssetResult<Vec<ListingSummary>> {
        let rows = sqlx::query(
            r#"
            SELECT *
            FROM listings
            WHERE seller_id = $1
              AND ($2::text IS NULL OR status::text = $2)
            ORDER BY created_at DESC
            LIMIT $3 OFFSET $4
            "#,
        )
        .bind(filter.seller_id)
        .bind(filter.status)
        .bind(filter.page_size.max(1))
        .bind((filter.page.max(1) - 1) * filter.page_size.max(1))
        .fetch_all(&self.pool)
        .await
        .map_err(map_asset_error)?;
        rows.iter().map(row_to_listing_summary).collect()
    }

    async fn list_all_admin_listings(
        &self,
        status: Option<String>,
        page: i64,
        page_size: i64,
    ) -> AppAssetResult<Vec<ListingSummary>> {
        let rows = sqlx::query(
            r#"
            SELECT *
            FROM listings
            WHERE ($1::text IS NULL OR status::text = $1)
            ORDER BY created_at DESC
            LIMIT $2 OFFSET $3
            "#,
        )
        .bind(status)
        .bind(page_size.max(1))
        .bind((page.max(1) - 1) * page_size.max(1))
        .fetch_all(&self.pool)
        .await
        .map_err(map_asset_error)?;
        rows.iter().map(row_to_listing_summary).collect()
    }

    async fn get_listing_admin(&self, listing_id: Uuid) -> AppAssetResult<Option<ListingSummary>> {
        let row = sqlx::query("SELECT * FROM listings WHERE id = $1 LIMIT 1")
            .bind(listing_id)
            .fetch_optional(&self.pool)
            .await
            .map_err(map_asset_error)?;
        row.as_ref().map(row_to_listing_summary).transpose()
    }

    async fn list_listing_events_admin(
        &self,
        listing_id: Uuid,
    ) -> AppAssetResult<Vec<ListingEventSummary>> {
        let rows = sqlx::query(
            "SELECT * FROM listing_events WHERE listing_id = $1 ORDER BY created_at DESC",
        )
        .bind(listing_id)
        .fetch_all(&self.pool)
        .await
        .map_err(map_asset_error)?;
        rows.iter().map(row_to_listing_event_summary).collect()
    }

    async fn publish_listing(
        &self,
        seller_user_id: Uuid,
        listing_id: Uuid,
        visibility: Option<ListingVisibility>,
        reason: Option<String>,
        request_id: Option<String>,
        correlation_id: Option<String>,
    ) -> AppAssetResult<Option<ListingSummary>> {
        let request_id = normalize_optional_non_empty(request_id);
        let correlation_id =
            normalize_optional_non_empty(correlation_id).or_else(|| request_id.clone());
        let reason = normalize_optional_non_empty(reason);
        let mut tx = self.pool.begin().await.map_err(map_asset_error)?;

        let listing_row = sqlx::query("SELECT * FROM listings WHERE id = $1 FOR UPDATE")
            .bind(listing_id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(map_asset_error)?;
        let Some(listing_row) = listing_row else {
            tx.commit().await.map_err(map_asset_error)?;
            return Ok(None);
        };
        let listing_seller_id: Uuid = listing_row
            .try_get("seller_id")
            .map_err(|_| AppAssetError::Internal)?;
        if listing_seller_id != seller_user_id {
            return Err(AppAssetError::Forbidden);
        }
        let from_status: ListingStatus = listing_row
            .try_get("status")
            .map_err(|_| AppAssetError::Internal)?;
        validate_listing_transition(from_status.clone(), ListingStatus::Active)?;
        let asset_id: Uuid = listing_row
            .try_get("asset_id")
            .map_err(|_| AppAssetError::Internal)?;
        let asset_version_id: Uuid = listing_row
            .try_get("asset_version_id")
            .map_err(|_| AppAssetError::Internal)?;

        let asset_row =
            sqlx::query("SELECT status, owner_user_id FROM data_assets WHERE id = $1 FOR UPDATE")
                .bind(asset_id)
                .fetch_one(&mut *tx)
                .await
                .map_err(map_asset_error)?;
        let asset_status: String = asset_row
            .try_get("status")
            .map_err(|_| AppAssetError::Internal)?;
        if asset_status != "approved" {
            return Err(AppAssetError::Unprocessable(
                "asset must be approved".to_string(),
            ));
        }
        let asset_owner_id: Uuid = asset_row
            .try_get("owner_user_id")
            .map_err(|_| AppAssetError::Internal)?;
        if asset_owner_id != seller_user_id {
            return Err(AppAssetError::Forbidden);
        }

        let version_status: Option<String> = sqlx::query_scalar(
            "SELECT status FROM data_asset_versions WHERE id = $1 AND asset_id = $2 LIMIT 1",
        )
        .bind(asset_version_id)
        .bind(asset_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(map_asset_error)?;
        if version_status.as_deref() != Some("approved") {
            return Err(AppAssetError::Unprocessable(
                "asset version must be approved".to_string(),
            ));
        }

        let active_sales_plan_count: i64 = sqlx::query_scalar(
            "SELECT COUNT(1)::bigint FROM sales_plans WHERE listing_id = $1 AND status = 'active'",
        )
        .bind(listing_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(map_asset_error)?;
        if active_sales_plan_count <= 0 {
            return Err(AppAssetError::Unprocessable(
                "listing requires at least one active sales plan".to_string(),
            ));
        }

        let duplicate_active: bool = sqlx::query_scalar(
            r#"
            SELECT EXISTS(
                SELECT 1
                FROM listings
                WHERE asset_version_id = $1
                  AND status = 'active'
                  AND id <> $2
            )
            "#,
        )
        .bind(asset_version_id)
        .bind(listing_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(map_asset_error)?;
        if duplicate_active {
            return Err(AppAssetError::Conflict(
                "active listing already exists for this asset version".to_string(),
            ));
        }

        let to_visibility = visibility.unwrap_or_else(|| {
            listing_row
                .try_get::<ListingVisibility, _>("visibility")
                .unwrap_or(ListingVisibility::Private)
        });
        let updated = sqlx::query(
            r#"
            UPDATE listings
            SET status = 'active',
                visibility = $2::listing_visibility,
                published_at = NOW(),
                paused_at = NULL,
                updated_by = $3,
                updated_at = NOW(),
                version = version + 1
            WHERE id = $1
            RETURNING *
            "#,
        )
        .bind(listing_id)
        .bind(listing_visibility_as_str(&to_visibility.clone()))
        .bind(seller_user_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(map_asset_error)?;
        let listing = row_to_listing_summary(&updated)?;

        let event_hash = format!(
            "{:x}",
            Sha256::digest(
                format!(
                    "{listing_id}:{seller_user_id}:listing.published:{:?}",
                    request_id
                )
                .as_bytes()
            )
        );
        sqlx::query(
            r#"
            INSERT INTO listing_events (
                id, listing_id, sales_plan_id, actor_id, actor_role, action, from_status, to_status,
                comment, metadata, event_hash, request_id, correlation_id, created_at
            ) VALUES (
                $1, $2, NULL, $3, 'seller', 'listing.published', $4, 'active',
                $5, '{}'::jsonb, $6, $7, $8, NOW()
            )
            "#,
        )
        .bind(Uuid::now_v7())
        .bind(listing_id)
        .bind(seller_user_id)
        .bind(listing_status_as_str(&from_status))
        .bind(reason.clone())
        .bind(event_hash.clone())
        .bind(optional_uuid_from_string(&request_id))
        .bind(optional_uuid_from_string(&correlation_id))
        .execute(&mut *tx)
        .await
        .map_err(map_asset_error)?;

        let audit_payload = serde_json::json!({
            "listing_id": listing.id,
            "sales_plan_id": serde_json::Value::Null,
            "sales_plan_version_id": serde_json::Value::Null,
            "asset_id": listing.asset_id,
            "asset_version_id": listing.asset_version_id,
            "from_status": listing_status_as_str(&from_status),
            "to_status": "active",
            "price_amount": serde_json::Value::Null,
            "currency": serde_json::Value::Null,
            "billing_model": serde_json::Value::Null,
            "license_scope": serde_json::Value::Null,
            "delivery_mode": serde_json::Value::Null,
            "request_id": request_id,
            "correlation_id": correlation_id,
        });
        sqlx::query(
            r#"
            INSERT INTO audit_logs (
                id, actor_user_id, actor_role, action, resource_type, resource_id,
                request_id, correlation_id, payload, event_hash, created_at
            ) VALUES (
                $1, $2, 'seller', 'listing.published', 'listing', $3,
                $4, $5, $6, $7, NOW()
            )
            "#,
        )
        .bind(Uuid::now_v7())
        .bind(seller_user_id)
        .bind(listing_id)
        .bind(request_id.clone())
        .bind(correlation_id.clone())
        .bind(audit_payload)
        .bind(format!(
            "{:x}",
            Sha256::digest(
                format!(
                    "{listing_id}:{seller_user_id}:listing.published.audit:{:?}",
                    request_id
                )
                .as_bytes()
            )
        ))
        .execute(&mut *tx)
        .await
        .map_err(map_asset_error)?;

        let outbox_payload = serde_json::json!({
            "event_id": Uuid::now_v7(),
            "event_type": "listing.published.v1",
            "schema_version": 1,
            "aggregate_type": "listing",
            "aggregate_id": listing.id,
            "actor_id": seller_user_id,
            "correlation_id": correlation_id,
            "causation_id": request_id,
            "occurred_at": OffsetDateTime::now_utc(),
            "payload": {
                "listing_id": listing.id,
                "seller_id": listing.seller_id,
                "asset_id": listing.asset_id,
                "asset_version_id": listing.asset_version_id,
                "status": "active",
                "visibility": listing_visibility_as_str(&listing.visibility.clone()),
            }
        });
        sqlx::query(
            r#"
            INSERT INTO outbox_events (
                id, event_type, event_version, subject, aggregate_type, aggregate_id, actor_user_id,
                correlation_id, causation_id, payload, metadata, status, max_attempts, next_attempt_at, occurred_at, created_at, updated_at
            ) VALUES (
                $1, 'listing.published.v1', 1, $2, 'listing', $3, $4,
                $5, $6, $7, '{}'::jsonb, 'pending', 10, NOW(), NOW(), NOW(), NOW()
            )
            "#,
        )
        .bind(Uuid::now_v7())
        .bind(format!("hermes.{}.listing.published.v1", self.nats_environment))
        .bind(listing.id)
        .bind(seller_user_id)
        .bind(correlation_id)
        .bind(optional_uuid_from_string(&request_id))
        .bind(outbox_payload)
        .execute(&mut *tx)
        .await
        .map_err(map_asset_error)?;

        tx.commit().await.map_err(map_asset_error)?;
        Ok(Some(listing))
    }

    async fn pause_listing(
        &self,
        seller_user_id: Uuid,
        listing_id: Uuid,
        reason: Option<String>,
        request_id: Option<String>,
        correlation_id: Option<String>,
    ) -> AppAssetResult<Option<ListingSummary>> {
        let request_id = normalize_optional_non_empty(request_id);
        let correlation_id =
            normalize_optional_non_empty(correlation_id).or_else(|| request_id.clone());
        let reason = normalize_optional_non_empty(reason);
        let mut tx = self.pool.begin().await.map_err(map_asset_error)?;

        let current = sqlx::query("SELECT * FROM listings WHERE id=$1 FOR UPDATE")
            .bind(listing_id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(map_asset_error)?;
        let Some(current) = current else {
            tx.commit().await.map_err(map_asset_error)?;
            return Ok(None);
        };
        let seller_id: Uuid = current
            .try_get("seller_id")
            .map_err(|_| AppAssetError::Internal)?;
        if seller_id != seller_user_id {
            return Err(AppAssetError::Forbidden);
        }
        let from_status: ListingStatus = current
            .try_get("status")
            .map_err(|_| AppAssetError::Internal)?;
        validate_listing_transition(from_status.clone(), ListingStatus::Paused)?;
        let updated = sqlx::query(
            r#"
            UPDATE listings
            SET status='paused',
                paused_at=NOW(),
                updated_by=$2,
                updated_at=NOW(),
                version=version+1
            WHERE id=$1
            RETURNING *
            "#,
        )
        .bind(listing_id)
        .bind(seller_user_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(map_asset_error)?;
        let listing = row_to_listing_summary(&updated)?;

        let event_hash = format!(
            "{:x}",
            Sha256::digest(
                format!(
                    "{listing_id}:{seller_user_id}:listing.paused:{:?}",
                    request_id
                )
                .as_bytes()
            )
        );
        sqlx::query(
            r#"
            INSERT INTO listing_events (
                id, listing_id, sales_plan_id, actor_id, actor_role, action, from_status, to_status,
                comment, metadata, event_hash, request_id, correlation_id, created_at
            ) VALUES (
                $1, $2, NULL, $3, 'seller', 'listing.paused', $4, 'paused',
                $5, '{}'::jsonb, $6, $7, $8, NOW()
            )
            "#,
        )
        .bind(Uuid::now_v7())
        .bind(listing_id)
        .bind(seller_user_id)
        .bind(listing_status_as_str(&from_status))
        .bind(reason)
        .bind(event_hash.clone())
        .bind(optional_uuid_from_string(&request_id))
        .bind(optional_uuid_from_string(&correlation_id))
        .execute(&mut *tx)
        .await
        .map_err(map_asset_error)?;

        let audit_payload = serde_json::json!({
            "listing_id": listing.id,
            "sales_plan_id": serde_json::Value::Null,
            "sales_plan_version_id": serde_json::Value::Null,
            "asset_id": listing.asset_id,
            "asset_version_id": listing.asset_version_id,
            "from_status": listing_status_as_str(&from_status),
            "to_status": "paused",
            "price_amount": serde_json::Value::Null,
            "currency": serde_json::Value::Null,
            "billing_model": serde_json::Value::Null,
            "license_scope": serde_json::Value::Null,
            "delivery_mode": serde_json::Value::Null,
            "request_id": request_id,
            "correlation_id": correlation_id,
        });
        sqlx::query(
            r#"
            INSERT INTO audit_logs (
                id, actor_user_id, actor_role, action, resource_type, resource_id,
                request_id, correlation_id, payload, event_hash, created_at
            ) VALUES (
                $1, $2, 'seller', 'listing.paused', 'listing', $3,
                $4, $5, $6, $7, NOW()
            )
            "#,
        )
        .bind(Uuid::now_v7())
        .bind(seller_user_id)
        .bind(listing.id)
        .bind(request_id.clone())
        .bind(correlation_id.clone())
        .bind(audit_payload)
        .bind(format!(
            "{:x}",
            Sha256::digest(
                format!(
                    "{listing_id}:{seller_user_id}:listing.paused.audit:{:?}",
                    request_id
                )
                .as_bytes()
            )
        ))
        .execute(&mut *tx)
        .await
        .map_err(map_asset_error)?;

        let outbox_payload = serde_json::json!({
            "event_id": Uuid::now_v7(),
            "event_type": "listing.paused.v1",
            "schema_version": 1,
            "aggregate_type": "listing",
            "aggregate_id": listing.id,
            "actor_id": seller_user_id,
            "correlation_id": correlation_id,
            "causation_id": request_id,
            "occurred_at": OffsetDateTime::now_utc(),
            "payload": {
                "listing_id": listing.id,
                "seller_id": listing.seller_id,
                "asset_id": listing.asset_id,
                "asset_version_id": listing.asset_version_id,
                "status": "paused",
                "visibility": listing_visibility_as_str(&listing.visibility.clone()),
            }
        });
        sqlx::query(
            r#"
            INSERT INTO outbox_events (
                id, event_type, event_version, subject, aggregate_type, aggregate_id, actor_user_id,
                correlation_id, causation_id, payload, metadata, status, max_attempts, next_attempt_at, occurred_at, created_at, updated_at
            ) VALUES (
                $1, 'listing.paused.v1', 1, $2, 'listing', $3, $4,
                $5, $6, $7, '{}'::jsonb, 'pending', 10, NOW(), NOW(), NOW(), NOW()
            )
            "#,
        )
        .bind(Uuid::now_v7())
        .bind(format!("hermes.{}.listing.paused.v1", self.nats_environment))
        .bind(listing.id)
        .bind(seller_user_id)
        .bind(correlation_id)
        .bind(optional_uuid_from_string(&request_id))
        .bind(outbox_payload)
        .execute(&mut *tx)
        .await
        .map_err(map_asset_error)?;

        tx.commit().await.map_err(map_asset_error)?;
        Ok(Some(listing))
    }

    async fn archive_listing(
        &self,
        seller_user_id: Uuid,
        listing_id: Uuid,
        reason: Option<String>,
        request_id: Option<String>,
        correlation_id: Option<String>,
    ) -> AppAssetResult<Option<ListingSummary>> {
        let request_id = normalize_optional_non_empty(request_id);
        let correlation_id =
            normalize_optional_non_empty(correlation_id).or_else(|| request_id.clone());
        let reason = normalize_optional_non_empty(reason);
        let mut tx = self.pool.begin().await.map_err(map_asset_error)?;

        let current = sqlx::query("SELECT * FROM listings WHERE id=$1 FOR UPDATE")
            .bind(listing_id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(map_asset_error)?;
        let Some(current) = current else {
            tx.commit().await.map_err(map_asset_error)?;
            return Ok(None);
        };
        let seller_id: Uuid = current
            .try_get("seller_id")
            .map_err(|_| AppAssetError::Internal)?;
        if seller_id != seller_user_id {
            return Err(AppAssetError::Forbidden);
        }
        let from_status: ListingStatus = current
            .try_get("status")
            .map_err(|_| AppAssetError::Internal)?;
        validate_listing_transition(from_status.clone(), ListingStatus::Archived)?;

        let updated = sqlx::query(
            r#"
            UPDATE listings
            SET status='archived',
                archived_at=NOW(),
                updated_by=$2,
                updated_at=NOW(),
                version=version+1
            WHERE id=$1
            RETURNING *
            "#,
        )
        .bind(listing_id)
        .bind(seller_user_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(map_asset_error)?;
        let listing = row_to_listing_summary(&updated)?;

        let event_hash = format!(
            "{:x}",
            Sha256::digest(
                format!(
                    "{listing_id}:{seller_user_id}:listing.archived:{:?}",
                    request_id
                )
                .as_bytes()
            )
        );
        sqlx::query(
            r#"
            INSERT INTO listing_events (
                id, listing_id, sales_plan_id, actor_id, actor_role, action, from_status, to_status,
                comment, metadata, event_hash, request_id, correlation_id, created_at
            ) VALUES (
                $1, $2, NULL, $3, 'seller', 'listing.archived', $4, 'archived',
                $5, '{}'::jsonb, $6, $7, $8, NOW()
            )
            "#,
        )
        .bind(Uuid::now_v7())
        .bind(listing.id)
        .bind(seller_user_id)
        .bind(listing_status_as_str(&from_status))
        .bind(reason)
        .bind(event_hash.clone())
        .bind(optional_uuid_from_string(&request_id))
        .bind(optional_uuid_from_string(&correlation_id))
        .execute(&mut *tx)
        .await
        .map_err(map_asset_error)?;

        let audit_payload = serde_json::json!({
            "listing_id": listing.id,
            "sales_plan_id": serde_json::Value::Null,
            "sales_plan_version_id": serde_json::Value::Null,
            "asset_id": listing.asset_id,
            "asset_version_id": listing.asset_version_id,
            "from_status": listing_status_as_str(&from_status),
            "to_status": "archived",
            "price_amount": serde_json::Value::Null,
            "currency": serde_json::Value::Null,
            "billing_model": serde_json::Value::Null,
            "license_scope": serde_json::Value::Null,
            "delivery_mode": serde_json::Value::Null,
            "request_id": request_id,
            "correlation_id": correlation_id,
        });
        sqlx::query(
            r#"
            INSERT INTO audit_logs (
                id, actor_user_id, actor_role, action, resource_type, resource_id,
                request_id, correlation_id, payload, event_hash, created_at
            ) VALUES (
                $1, $2, 'seller', 'listing.archived', 'listing', $3,
                $4, $5, $6, $7, NOW()
            )
            "#,
        )
        .bind(Uuid::now_v7())
        .bind(seller_user_id)
        .bind(listing.id)
        .bind(request_id.clone())
        .bind(correlation_id.clone())
        .bind(audit_payload)
        .bind(format!(
            "{:x}",
            Sha256::digest(
                format!(
                    "{listing_id}:{seller_user_id}:listing.archived.audit:{:?}",
                    request_id
                )
                .as_bytes()
            )
        ))
        .execute(&mut *tx)
        .await
        .map_err(map_asset_error)?;

        let outbox_payload = serde_json::json!({
            "event_id": Uuid::now_v7(),
            "event_type": "listing.archived.v1",
            "schema_version": 1,
            "aggregate_type": "listing",
            "aggregate_id": listing.id,
            "actor_id": seller_user_id,
            "correlation_id": correlation_id,
            "causation_id": request_id,
            "occurred_at": OffsetDateTime::now_utc(),
            "payload": {
                "listing_id": listing.id,
                "seller_id": listing.seller_id,
                "asset_id": listing.asset_id,
                "asset_version_id": listing.asset_version_id,
                "status": "archived",
                "visibility": listing_visibility_as_str(&listing.visibility.clone()),
            }
        });
        sqlx::query(
            r#"
            INSERT INTO outbox_events (
                id, event_type, event_version, subject, aggregate_type, aggregate_id, actor_user_id,
                correlation_id, causation_id, payload, metadata, status, max_attempts, next_attempt_at, occurred_at, created_at, updated_at
            ) VALUES (
                $1, 'listing.archived.v1', 1, $2, 'listing', $3, $4,
                $5, $6, $7, '{}'::jsonb, 'pending', 10, NOW(), NOW(), NOW(), NOW()
            )
            "#,
        )
        .bind(Uuid::now_v7())
        .bind(format!("hermes.{}.listing.archived.v1", self.nats_environment))
        .bind(listing.id)
        .bind(seller_user_id)
        .bind(correlation_id)
        .bind(optional_uuid_from_string(&request_id))
        .bind(outbox_payload)
        .execute(&mut *tx)
        .await
        .map_err(map_asset_error)?;

        tx.commit().await.map_err(map_asset_error)?;
        Ok(Some(listing))
    }

    async fn force_unlist_listing(
        &self,
        admin_user_id: Uuid,
        listing_id: Uuid,
        reason: String,
        request_id: Option<String>,
        correlation_id: Option<String>,
    ) -> AppAssetResult<Option<ListingSummary>> {
        let request_id = normalize_optional_non_empty(request_id);
        let correlation_id =
            normalize_optional_non_empty(correlation_id).or_else(|| request_id.clone());
        let reason = reason.trim().to_string();
        let mut tx = self.pool.begin().await.map_err(map_asset_error)?;
        let current = sqlx::query("SELECT * FROM listings WHERE id=$1 FOR UPDATE")
            .bind(listing_id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(map_asset_error)?;
        let Some(current) = current else {
            tx.commit().await.map_err(map_asset_error)?;
            return Ok(None);
        };
        let from_status: ListingStatus = current
            .try_get("status")
            .map_err(|_| AppAssetError::Internal)?;
        validate_listing_transition(from_status.clone(), ListingStatus::ForceUnlisted)?;
        let updated = sqlx::query(
            r#"
            UPDATE listings
            SET status='force_unlisted',
                force_unlisted_at=NOW(),
                force_unlisted_by=$2,
                force_unlisted_reason=$3,
                updated_by=$2,
                updated_at=NOW(),
                version=version+1
            WHERE id=$1
            RETURNING *
            "#,
        )
        .bind(listing_id)
        .bind(admin_user_id)
        .bind(reason.clone())
        .fetch_one(&mut *tx)
        .await
        .map_err(map_asset_error)?;
        let listing = row_to_listing_summary(&updated)?;

        sqlx::query(
            r#"
            UPDATE sales_plans
            SET status='paused',
                paused_at=NOW(),
                updated_by=$2,
                updated_at=NOW(),
                version=version+1
            WHERE listing_id=$1
              AND status='active'
            "#,
        )
        .bind(listing_id)
        .bind(admin_user_id)
        .execute(&mut *tx)
        .await
        .map_err(map_asset_error)?;

        let event_hash = format!(
            "{:x}",
            Sha256::digest(
                format!(
                    "{listing_id}:{admin_user_id}:listing.force_unlisted:{:?}",
                    request_id
                )
                .as_bytes()
            )
        );
        sqlx::query(
            r#"
            INSERT INTO listing_events (
                id, listing_id, sales_plan_id, actor_id, actor_role, action, from_status, to_status,
                comment, metadata, event_hash, request_id, correlation_id, created_at
            ) VALUES (
                $1, $2, NULL, $3, 'admin', 'listing.force_unlisted', $4, 'force_unlisted',
                $5, '{}'::jsonb, $6, $7, $8, NOW()
            )
            "#,
        )
        .bind(Uuid::now_v7())
        .bind(listing.id)
        .bind(admin_user_id)
        .bind(listing_status_as_str(&from_status))
        .bind(reason.clone())
        .bind(event_hash.clone())
        .bind(optional_uuid_from_string(&request_id))
        .bind(optional_uuid_from_string(&correlation_id))
        .execute(&mut *tx)
        .await
        .map_err(map_asset_error)?;

        let audit_payload = serde_json::json!({
            "listing_id": listing.id,
            "sales_plan_id": serde_json::Value::Null,
            "sales_plan_version_id": serde_json::Value::Null,
            "asset_id": listing.asset_id,
            "asset_version_id": listing.asset_version_id,
            "from_status": listing_status_as_str(&from_status),
            "to_status": "force_unlisted",
            "price_amount": serde_json::Value::Null,
            "currency": serde_json::Value::Null,
            "billing_model": serde_json::Value::Null,
            "license_scope": serde_json::Value::Null,
            "delivery_mode": serde_json::Value::Null,
            "request_id": request_id,
            "correlation_id": correlation_id,
        });
        sqlx::query(
            r#"
            INSERT INTO audit_logs (
                id, actor_user_id, actor_role, action, resource_type, resource_id,
                request_id, correlation_id, payload, event_hash, created_at
            ) VALUES (
                $1, $2, 'admin', 'listing.force_unlisted', 'listing', $3,
                $4, $5, $6, $7, NOW()
            )
            "#,
        )
        .bind(Uuid::now_v7())
        .bind(admin_user_id)
        .bind(listing.id)
        .bind(request_id.clone())
        .bind(correlation_id.clone())
        .bind(audit_payload)
        .bind(format!(
            "{:x}",
            Sha256::digest(
                format!(
                    "{listing_id}:{admin_user_id}:listing.force_unlisted.audit:{:?}",
                    request_id
                )
                .as_bytes()
            )
        ))
        .execute(&mut *tx)
        .await
        .map_err(map_asset_error)?;

        let outbox_payload = serde_json::json!({
            "event_id": Uuid::now_v7(),
            "event_type": "listing.force_unlisted.v1",
            "schema_version": 1,
            "aggregate_type": "listing",
            "aggregate_id": listing.id,
            "actor_id": admin_user_id,
            "correlation_id": correlation_id,
            "causation_id": request_id,
            "occurred_at": OffsetDateTime::now_utc(),
            "payload": {
                "listing_id": listing.id,
                "seller_id": listing.seller_id,
                "asset_id": listing.asset_id,
                "asset_version_id": listing.asset_version_id,
                "status": "force_unlisted",
                "visibility": listing_visibility_as_str(&listing.visibility.clone()),
            }
        });
        sqlx::query(
            r#"
            INSERT INTO outbox_events (
                id, event_type, event_version, subject, aggregate_type, aggregate_id, actor_user_id,
                correlation_id, causation_id, payload, metadata, status, max_attempts, next_attempt_at, occurred_at, created_at, updated_at
            ) VALUES (
                $1, 'listing.force_unlisted.v1', 1, $2, 'listing', $3, $4,
                $5, $6, $7, '{}'::jsonb, 'pending', 10, NOW(), NOW(), NOW(), NOW()
            )
            "#,
        )
        .bind(Uuid::now_v7())
        .bind(format!(
            "hermes.{}.listing.force_unlisted.v1",
            self.nats_environment
        ))
        .bind(listing.id)
        .bind(admin_user_id)
        .bind(correlation_id)
        .bind(optional_uuid_from_string(&request_id))
        .bind(outbox_payload)
        .execute(&mut *tx)
        .await
        .map_err(map_asset_error)?;

        tx.commit().await.map_err(map_asset_error)?;
        Ok(Some(listing))
    }

    async fn restore_listing(
        &self,
        admin_user_id: Uuid,
        listing_id: Uuid,
        req: RestoreListingRequest,
        request_id: Option<String>,
        correlation_id: Option<String>,
    ) -> AppAssetResult<Option<ListingSummary>> {
        let request_id = normalize_optional_non_empty(request_id);
        let correlation_id =
            normalize_optional_non_empty(correlation_id).or_else(|| request_id.clone());
        let reason = normalize_optional_non_empty(req.reason);
        let mut tx = self.pool.begin().await.map_err(map_asset_error)?;

        let current = sqlx::query("SELECT * FROM listings WHERE id=$1 FOR UPDATE")
            .bind(listing_id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(map_asset_error)?;
        let Some(current) = current else {
            tx.commit().await.map_err(map_asset_error)?;
            return Ok(None);
        };
        let from_status: ListingStatus = current
            .try_get("status")
            .map_err(|_| AppAssetError::Internal)?;
        if from_status != ListingStatus::ForceUnlisted {
            return Err(AppAssetError::Unprocessable(
                "only force_unlisted listing can be restored".to_string(),
            ));
        }
        let updated = sqlx::query(
            r#"
            UPDATE listings
            SET status='paused',
                paused_at=NOW(),
                updated_by=$2,
                updated_at=NOW(),
                version=version+1
            WHERE id=$1
            RETURNING *
            "#,
        )
        .bind(listing_id)
        .bind(admin_user_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(map_asset_error)?;
        let listing = row_to_listing_summary(&updated)?;

        let event_hash = format!(
            "{:x}",
            Sha256::digest(
                format!(
                    "{listing_id}:{admin_user_id}:listing.restored:{:?}",
                    request_id
                )
                .as_bytes()
            )
        );
        sqlx::query(
            r#"
            INSERT INTO listing_events (
                id, listing_id, sales_plan_id, actor_id, actor_role, action, from_status, to_status,
                comment, metadata, event_hash, request_id, correlation_id, created_at
            ) VALUES (
                $1, $2, NULL, $3, 'admin', 'listing.restored', 'force_unlisted', 'paused',
                $4, '{}'::jsonb, $5, $6, $7, NOW()
            )
            "#,
        )
        .bind(Uuid::now_v7())
        .bind(listing.id)
        .bind(admin_user_id)
        .bind(reason)
        .bind(event_hash.clone())
        .bind(optional_uuid_from_string(&request_id))
        .bind(optional_uuid_from_string(&correlation_id))
        .execute(&mut *tx)
        .await
        .map_err(map_asset_error)?;

        let audit_payload = serde_json::json!({
            "listing_id": listing.id,
            "sales_plan_id": serde_json::Value::Null,
            "sales_plan_version_id": serde_json::Value::Null,
            "asset_id": listing.asset_id,
            "asset_version_id": listing.asset_version_id,
            "from_status": "force_unlisted",
            "to_status": "paused",
            "price_amount": serde_json::Value::Null,
            "currency": serde_json::Value::Null,
            "billing_model": serde_json::Value::Null,
            "license_scope": serde_json::Value::Null,
            "delivery_mode": serde_json::Value::Null,
            "request_id": request_id,
            "correlation_id": correlation_id,
        });
        sqlx::query(
            r#"
            INSERT INTO audit_logs (
                id, actor_user_id, actor_role, action, resource_type, resource_id,
                request_id, correlation_id, payload, event_hash, created_at
            ) VALUES (
                $1, $2, 'admin', 'listing.restored', 'listing', $3,
                $4, $5, $6, $7, NOW()
            )
            "#,
        )
        .bind(Uuid::now_v7())
        .bind(admin_user_id)
        .bind(listing.id)
        .bind(request_id.clone())
        .bind(correlation_id.clone())
        .bind(audit_payload)
        .bind(format!(
            "{:x}",
            Sha256::digest(
                format!(
                    "{listing_id}:{admin_user_id}:listing.restored.audit:{:?}",
                    request_id
                )
                .as_bytes()
            )
        ))
        .execute(&mut *tx)
        .await
        .map_err(map_asset_error)?;

        let outbox_payload = serde_json::json!({
            "event_id": Uuid::now_v7(),
            "event_type": "listing.restored.v1",
            "schema_version": 1,
            "aggregate_type": "listing",
            "aggregate_id": listing.id,
            "actor_id": admin_user_id,
            "correlation_id": correlation_id,
            "causation_id": request_id,
            "occurred_at": OffsetDateTime::now_utc(),
            "payload": {
                "listing_id": listing.id,
                "seller_id": listing.seller_id,
                "asset_id": listing.asset_id,
                "asset_version_id": listing.asset_version_id,
                "status": "paused",
                "visibility": listing_visibility_as_str(&listing.visibility.clone()),
            }
        });
        sqlx::query(
            r#"
            INSERT INTO outbox_events (
                id, event_type, event_version, subject, aggregate_type, aggregate_id, actor_user_id,
                correlation_id, causation_id, payload, metadata, status, max_attempts, next_attempt_at, occurred_at, created_at, updated_at
            ) VALUES (
                $1, 'listing.restored.v1', 1, $2, 'listing', $3, $4,
                $5, $6, $7, '{}'::jsonb, 'pending', 10, NOW(), NOW(), NOW(), NOW()
            )
            "#,
        )
        .bind(Uuid::now_v7())
        .bind(format!("hermes.{}.listing.restored.v1", self.nats_environment))
        .bind(listing.id)
        .bind(admin_user_id)
        .bind(correlation_id)
        .bind(optional_uuid_from_string(&request_id))
        .bind(outbox_payload)
        .execute(&mut *tx)
        .await
        .map_err(map_asset_error)?;

        tx.commit().await.map_err(map_asset_error)?;
        Ok(Some(listing))
    }

    async fn create_sales_plan(
        &self,
        seller_user_id: Uuid,
        listing_id: Uuid,
        req: CreateSalesPlanRequest,
        idempotency_key: Option<String>,
        request_id: Option<String>,
        correlation_id: Option<String>,
    ) -> AppAssetResult<SalesPlanSummary> {
        let request_id = normalize_optional_non_empty(request_id);
        let correlation_id =
            normalize_optional_non_empty(correlation_id).or_else(|| request_id.clone());
        let idempotency_key = normalize_optional_non_empty(idempotency_key);
        if let Some(ref idem) = idempotency_key
            && let Some(row) = sqlx::query(
                r#"
                SELECT sp.*, spv.id AS active_version_id
                FROM sales_plans sp
                LEFT JOIN sales_plan_versions spv
                  ON spv.sales_plan_id = sp.id
                 AND spv.version_no = sp.active_version_no
                WHERE sp.seller_id = $1 AND sp.listing_id = $2 AND sp.idempotency_key = $3
                LIMIT 1
                "#,
            )
            .bind(seller_user_id)
            .bind(listing_id)
            .bind(idem)
            .fetch_optional(&self.pool)
            .await
            .map_err(map_asset_error)?
        {
            return row_to_sales_plan_summary(&row);
        }

        if req.valid_days.is_some_and(|x| x <= 0)
            || req.download_limit.is_some_and(|x| x < 0)
            || req.api_call_limit.is_some_and(|x| x < 0)
            || req.api_rate_limit_per_minute.is_some_and(|x| x < 0)
        {
            return Err(AppAssetError::InvalidInput(
                "invalid sales plan limits".to_string(),
            ));
        }
        if req.currency.len() != 3 || req.currency != req.currency.to_ascii_uppercase() {
            return Err(AppAssetError::InvalidInput(
                "currency must be uppercase 3-char code".to_string(),
            ));
        }
        let price_amount = parse_price_amount_decimal(&req.price_amount)?;

        let mut tx = self.pool.begin().await.map_err(map_asset_error)?;
        let listing_row = sqlx::query("SELECT * FROM listings WHERE id = $1 FOR UPDATE")
            .bind(listing_id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(map_asset_error)?
            .ok_or(AppAssetError::NotFound)?;
        let listing_seller_id: Uuid = listing_row
            .try_get("seller_id")
            .map_err(|_| AppAssetError::Internal)?;
        if listing_seller_id != seller_user_id {
            return Err(AppAssetError::Forbidden);
        }
        let listing_status: ListingStatus = listing_row
            .try_get("status")
            .map_err(|_| AppAssetError::Internal)?;
        if matches!(
            listing_status,
            ListingStatus::Archived | ListingStatus::ForceUnlisted
        ) {
            return Err(AppAssetError::Unprocessable(
                "listing does not allow sales plan changes".to_string(),
            ));
        }

        let asset_id: Uuid = listing_row
            .try_get("asset_id")
            .map_err(|_| AppAssetError::Internal)?;
        let asset_version_id: Uuid = listing_row
            .try_get("asset_version_id")
            .map_err(|_| AppAssetError::Internal)?;
        let req_currency = req.currency.clone();
        let req_terms = req.terms.clone();
        let req_billing_model = req.billing_model.clone();
        let req_license_scope = req.license_scope.clone();
        let req_delivery_mode = req.delivery_mode.clone();
        let sales_plan_id = Uuid::now_v7();
        let plan_row = sqlx::query(
            r#"
            INSERT INTO sales_plans (
                id, listing_id, seller_id, asset_id, asset_version_id, name, description,
                status, billing_model, license_scope, delivery_mode, currency, price_amount,
                valid_days, download_limit, api_call_limit, api_rate_limit_per_minute,
                min_purchase_quantity, max_purchase_quantity, terms, active_version_no, idempotency_key,
                created_by, created_at, updated_at
            ) VALUES (
                $1, $2, $3, $4, $5, $6, $7,
                'draft', $8::billing_model, $9::license_scope, $10::delivery_mode, $11, $12,
                $13, $14, $15, $16,
                $17, $18, $19, 1, $20,
                $21, NOW(), NOW()
            )
            RETURNING *
            "#,
        )
        .bind(sales_plan_id)
        .bind(listing_id)
        .bind(seller_user_id)
        .bind(asset_id)
        .bind(asset_version_id)
        .bind(req.name.trim())
        .bind(req.description.as_deref().map(str::trim))
        .bind(billing_model_as_str(&req_billing_model))
        .bind(license_scope_as_str(&req_license_scope))
        .bind(delivery_mode_as_str(&req_delivery_mode))
        .bind(req_currency.clone())
        .bind(price_amount)
        .bind(req.valid_days)
        .bind(req.download_limit)
        .bind(req.api_call_limit)
        .bind(req.api_rate_limit_per_minute)
        .bind(req.min_purchase_quantity.unwrap_or(1).max(1))
        .bind(req.max_purchase_quantity)
        .bind(req_terms.clone())
        .bind(idempotency_key)
        .bind(seller_user_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(map_asset_error)?;

        let snapshot = serde_json::json!({
            "sales_plan_id": sales_plan_id,
            "listing_id": listing_id,
            "asset_id": asset_id,
            "asset_version_id": asset_version_id,
            "name": req.name.trim(),
            "billing_model": billing_model_as_str(&req_billing_model),
            "license_scope": license_scope_as_str(&req_license_scope),
            "delivery_mode": delivery_mode_as_str(&req_delivery_mode),
            "currency": req_currency.clone(),
            "price_amount": decimal_to_price_string(price_amount),
            "valid_days": req.valid_days,
            "download_limit": req.download_limit,
            "api_call_limit": req.api_call_limit,
            "api_rate_limit_per_minute": req.api_rate_limit_per_minute,
            "terms": req_terms.clone(),
        });
        let snapshot_hash = format!("{:x}", Sha256::digest(snapshot.to_string().as_bytes()));
        let sales_plan_version_id = Uuid::now_v7();
        sqlx::query(
            r#"
            INSERT INTO sales_plan_versions (
                id, sales_plan_id, version_no, listing_id, asset_id, asset_version_id,
                name, description, billing_model, license_scope, delivery_mode, currency, price_amount,
                valid_days, download_limit, api_call_limit, api_rate_limit_per_minute, terms, snapshot_hash, created_by, created_at
            ) VALUES (
                $1, $2, 1, $3, $4, $5,
                $6, $7, $8::billing_model, $9::license_scope, $10::delivery_mode, $11, $12,
                $13, $14, $15, $16, $17, $18, $19, NOW()
            )
            "#,
        )
        .bind(sales_plan_version_id)
        .bind(sales_plan_id)
        .bind(listing_id)
        .bind(asset_id)
        .bind(asset_version_id)
        .bind(req.name.trim())
        .bind(req.description.as_deref().map(str::trim))
        .bind(billing_model_as_str(&req_billing_model))
        .bind(license_scope_as_str(&req_license_scope))
        .bind(delivery_mode_as_str(&req_delivery_mode))
        .bind(req_currency)
        .bind(price_amount)
        .bind(req.valid_days)
        .bind(req.download_limit)
        .bind(req.api_call_limit)
        .bind(req.api_rate_limit_per_minute)
        .bind(req_terms)
        .bind(snapshot_hash)
        .bind(seller_user_id)
        .execute(&mut *tx)
        .await
        .map_err(map_asset_error)?;

        let event_hash = format!(
            "{:x}",
            Sha256::digest(
                format!(
                    "{sales_plan_id}:{seller_user_id}:sales_plan.created:{:?}",
                    request_id
                )
                .as_bytes()
            )
        );
        sqlx::query(
            r#"
            INSERT INTO listing_events (
                id, listing_id, sales_plan_id, actor_id, actor_role, action, from_status, to_status,
                comment, metadata, event_hash, request_id, correlation_id, created_at
            ) VALUES (
                $1, $2, $3, $4, 'seller', 'sales_plan.created', NULL, 'draft',
                NULL, '{}'::jsonb, $5, $6, $7, NOW()
            )
            "#,
        )
        .bind(Uuid::now_v7())
        .bind(listing_id)
        .bind(sales_plan_id)
        .bind(seller_user_id)
        .bind(event_hash.clone())
        .bind(optional_uuid_from_string(&request_id))
        .bind(optional_uuid_from_string(&correlation_id))
        .execute(&mut *tx)
        .await
        .map_err(map_asset_error)?;

        let audit_payload = serde_json::json!({
            "listing_id": listing_id,
            "sales_plan_id": sales_plan_id,
            "sales_plan_version_id": sales_plan_version_id,
            "asset_id": asset_id,
            "asset_version_id": asset_version_id,
            "from_status": serde_json::Value::Null,
            "to_status": "draft",
            "price_amount": decimal_to_price_string(price_amount),
            "currency": plan_row.try_get::<String, _>("currency").unwrap_or_else(|_| "CNY".to_string()),
            "billing_model": plan_row.try_get::<String, _>("billing_model").unwrap_or_else(|_| "one_time".to_string()),
            "license_scope": plan_row.try_get::<String, _>("license_scope").unwrap_or_else(|_| "download_once".to_string()),
            "delivery_mode": plan_row.try_get::<String, _>("delivery_mode").unwrap_or_else(|_| "download".to_string()),
            "request_id": request_id,
            "correlation_id": correlation_id,
        });
        sqlx::query(
            r#"
            INSERT INTO audit_logs (
                id, actor_user_id, actor_role, action, resource_type, resource_id,
                request_id, correlation_id, payload, event_hash, created_at
            ) VALUES (
                $1, $2, 'seller', 'sales_plan.created', 'sales_plan', $3,
                $4, $5, $6, $7, NOW()
            )
            "#,
        )
        .bind(Uuid::now_v7())
        .bind(seller_user_id)
        .bind(sales_plan_id)
        .bind(request_id.clone())
        .bind(correlation_id.clone())
        .bind(audit_payload)
        .bind(format!(
            "{:x}",
            Sha256::digest(
                format!(
                    "{sales_plan_id}:{seller_user_id}:sales_plan.created.audit:{:?}",
                    request_id
                )
                .as_bytes()
            )
        ))
        .execute(&mut *tx)
        .await
        .map_err(map_asset_error)?;

        let outbox_payload = serde_json::json!({
            "event_id": Uuid::now_v7(),
            "event_type": "sales_plan.created.v1",
            "schema_version": 1,
            "aggregate_type": "sales_plan",
            "aggregate_id": sales_plan_id,
            "actor_id": seller_user_id,
            "correlation_id": correlation_id,
            "causation_id": request_id,
            "occurred_at": OffsetDateTime::now_utc(),
            "payload": {
                "sales_plan_id": sales_plan_id,
                "sales_plan_version_id": sales_plan_version_id,
                "listing_id": listing_id,
                "seller_id": seller_user_id,
                "asset_id": asset_id,
                "asset_version_id": asset_version_id,
                "billing_model": plan_row.try_get::<String, _>("billing_model").unwrap_or_else(|_| "one_time".to_string()),
                "license_scope": plan_row.try_get::<String, _>("license_scope").unwrap_or_else(|_| "download_once".to_string()),
                "delivery_mode": plan_row.try_get::<String, _>("delivery_mode").unwrap_or_else(|_| "download".to_string()),
                "currency": plan_row.try_get::<String, _>("currency").unwrap_or_else(|_| "CNY".to_string()),
                "price_amount": decimal_to_price_string(price_amount),
                "status": "draft"
            }
        });
        sqlx::query(
            r#"
            INSERT INTO outbox_events (
                id, event_type, event_version, subject, aggregate_type, aggregate_id, actor_user_id,
                correlation_id, causation_id, payload, metadata, status, max_attempts, next_attempt_at, occurred_at, created_at, updated_at
            ) VALUES (
                $1, 'sales_plan.created.v1', 1, $2, 'sales_plan', $3, $4,
                $5, $6, $7, '{}'::jsonb, 'pending', 10, NOW(), NOW(), NOW(), NOW()
            )
            "#,
        )
        .bind(Uuid::now_v7())
        .bind(format!("hermes.{}.sales_plan.created.v1", self.nats_environment))
        .bind(sales_plan_id)
        .bind(seller_user_id)
        .bind(correlation_id)
        .bind(optional_uuid_from_string(&request_id))
        .bind(outbox_payload)
        .execute(&mut *tx)
        .await
        .map_err(map_asset_error)?;

        let result_row = sqlx::query(
            r#"
            SELECT sp.*, spv.id AS active_version_id
            FROM sales_plans sp
            LEFT JOIN sales_plan_versions spv
              ON spv.sales_plan_id = sp.id
             AND spv.version_no = sp.active_version_no
            WHERE sp.id = $1
            LIMIT 1
            "#,
        )
        .bind(sales_plan_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(map_asset_error)?;

        tx.commit().await.map_err(map_asset_error)?;
        row_to_sales_plan_summary(&result_row)
    }

    async fn list_sales_plans_for_listing_seller(
        &self,
        seller_user_id: Uuid,
        listing_id: Uuid,
    ) -> AppAssetResult<Vec<SalesPlanSummary>> {
        let rows = sqlx::query(
            r#"
            SELECT sp.*, spv.id AS active_version_id
            FROM sales_plans sp
            LEFT JOIN sales_plan_versions spv
              ON spv.sales_plan_id = sp.id
             AND spv.version_no = sp.active_version_no
            WHERE sp.seller_id = $1
              AND sp.listing_id = $2
            ORDER BY sp.created_at DESC
            "#,
        )
        .bind(seller_user_id)
        .bind(listing_id)
        .fetch_all(&self.pool)
        .await
        .map_err(map_asset_error)?;
        rows.iter().map(row_to_sales_plan_summary).collect()
    }

    async fn update_sales_plan(
        &self,
        seller_user_id: Uuid,
        sales_plan_id: Uuid,
        req: UpdateSalesPlanRequest,
        request_id: Option<String>,
        correlation_id: Option<String>,
    ) -> AppAssetResult<Option<SalesPlanSummary>> {
        let request_id = normalize_optional_non_empty(request_id);
        let correlation_id =
            normalize_optional_non_empty(correlation_id).or_else(|| request_id.clone());
        let mut tx = self.pool.begin().await.map_err(map_asset_error)?;

        let current_row = sqlx::query("SELECT * FROM sales_plans WHERE id = $1 FOR UPDATE")
            .bind(sales_plan_id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(map_asset_error)?;
        let Some(current_row) = current_row else {
            tx.commit().await.map_err(map_asset_error)?;
            return Ok(None);
        };
        let seller_id: Uuid = current_row
            .try_get("seller_id")
            .map_err(|_| AppAssetError::Internal)?;
        if seller_id != seller_user_id {
            return Err(AppAssetError::Forbidden);
        }
        let listing_id: Uuid = current_row
            .try_get("listing_id")
            .map_err(|_| AppAssetError::Internal)?;
        let listing_status: String =
            sqlx::query_scalar("SELECT status::text FROM listings WHERE id = $1 LIMIT 1")
                .bind(listing_id)
                .fetch_one(&mut *tx)
                .await
                .map_err(map_asset_error)?;
        if listing_status == "archived" || listing_status == "force_unlisted" {
            return Err(AppAssetError::Unprocessable(
                "listing does not allow sales plan changes".to_string(),
            ));
        }

        let currency = req.currency.clone().unwrap_or_else(|| {
            current_row
                .try_get("currency")
                .unwrap_or_else(|_| "CNY".to_string())
        });
        if currency.len() != 3 || currency != currency.to_ascii_uppercase() {
            return Err(AppAssetError::InvalidInput(
                "currency must be uppercase 3-char code".to_string(),
            ));
        }
        let current_price: Decimal = current_row
            .try_get("price_amount")
            .map_err(|_| AppAssetError::Internal)?;
        let price_amount = if let Some(p) = req.price_amount.as_deref() {
            parse_price_amount_decimal(p)?
        } else {
            current_price
        };

        let valid_days = req
            .valid_days
            .or_else(|| current_row.try_get("valid_days").ok());
        let download_limit = req
            .download_limit
            .or_else(|| current_row.try_get("download_limit").ok());
        let api_call_limit = req
            .api_call_limit
            .or_else(|| current_row.try_get("api_call_limit").ok());
        let api_rate_limit_per_minute = req
            .api_rate_limit_per_minute
            .or_else(|| current_row.try_get("api_rate_limit_per_minute").ok());
        if valid_days.is_some_and(|x| x <= 0)
            || download_limit.is_some_and(|x| x < 0)
            || api_call_limit.is_some_and(|x| x < 0)
            || api_rate_limit_per_minute.is_some_and(|x| x < 0)
        {
            return Err(AppAssetError::InvalidInput(
                "invalid sales plan limits".to_string(),
            ));
        }

        let name = req.name.clone().unwrap_or_else(|| {
            current_row
                .try_get("name")
                .unwrap_or_else(|_| "".to_string())
        });
        if name.trim().is_empty() {
            return Err(AppAssetError::InvalidInput("name is required".to_string()));
        }
        let description = req
            .description
            .clone()
            .or_else(|| current_row.try_get("description").ok().flatten());
        let billing_model = req.billing_model.clone().unwrap_or_else(|| {
            current_row
                .try_get::<BillingModel, _>("billing_model")
                .unwrap_or(BillingModel::OneTime)
        });
        let license_scope = req.license_scope.clone().unwrap_or_else(|| {
            current_row
                .try_get::<LicenseScope, _>("license_scope")
                .unwrap_or(LicenseScope::DownloadOnce)
        });
        let delivery_mode = req.delivery_mode.clone().unwrap_or_else(|| {
            current_row
                .try_get::<DeliveryMode, _>("delivery_mode")
                .unwrap_or(DeliveryMode::Download)
        });
        let min_purchase_quantity = req
            .min_purchase_quantity
            .or_else(|| current_row.try_get("min_purchase_quantity").ok())
            .unwrap_or(1)
            .max(1);
        let max_purchase_quantity = req
            .max_purchase_quantity
            .or_else(|| current_row.try_get("max_purchase_quantity").ok());
        let terms = req
            .terms
            .clone()
            .or_else(|| current_row.try_get("terms").ok())
            .unwrap_or_else(|| serde_json::json!({}));
        let status: SalesPlanStatus = current_row
            .try_get("status")
            .map_err(|_| AppAssetError::Internal)?;
        if status == SalesPlanStatus::Archived {
            return Err(AppAssetError::Unprocessable(
                "archived sales plan cannot be updated".to_string(),
            ));
        }

        let active_version_no: i32 = current_row
            .try_get("active_version_no")
            .map_err(|_| AppAssetError::Internal)?;
        let next_version_no = active_version_no + 1;
        let asset_id: Uuid = current_row
            .try_get("asset_id")
            .map_err(|_| AppAssetError::Internal)?;
        let asset_version_id: Uuid = current_row
            .try_get("asset_version_id")
            .map_err(|_| AppAssetError::Internal)?;
        let version_id = Uuid::now_v7();
        let snapshot = serde_json::json!({
            "sales_plan_id": sales_plan_id,
            "listing_id": listing_id,
            "asset_id": asset_id,
            "asset_version_id": asset_version_id,
            "name": name.trim(),
            "description": description,
            "billing_model": billing_model_as_str(&billing_model.clone()),
            "license_scope": license_scope_as_str(&license_scope.clone()),
            "delivery_mode": delivery_mode_as_str(&delivery_mode.clone()),
            "currency": currency,
            "price_amount": decimal_to_price_string(price_amount),
            "valid_days": valid_days,
            "download_limit": download_limit,
            "api_call_limit": api_call_limit,
            "api_rate_limit_per_minute": api_rate_limit_per_minute,
            "terms": terms,
        });
        let snapshot_hash = format!("{:x}", Sha256::digest(snapshot.to_string().as_bytes()));
        sqlx::query(
            r#"
            INSERT INTO sales_plan_versions (
                id, sales_plan_id, version_no, listing_id, asset_id, asset_version_id,
                name, description, billing_model, license_scope, delivery_mode, currency, price_amount,
                valid_days, download_limit, api_call_limit, api_rate_limit_per_minute,
                terms, snapshot_hash, created_by, created_at
            ) VALUES (
                $1, $2, $3, $4, $5, $6,
                $7, $8, $9::billing_model, $10::license_scope, $11::delivery_mode, $12, $13,
                $14, $15, $16, $17,
                $18, $19, $20, NOW()
            )
            "#,
        )
        .bind(version_id)
        .bind(sales_plan_id)
        .bind(next_version_no)
        .bind(listing_id)
        .bind(asset_id)
        .bind(asset_version_id)
        .bind(name.trim())
        .bind(description.as_deref().map(str::trim))
        .bind(billing_model_as_str(&billing_model.clone()))
        .bind(license_scope_as_str(&license_scope.clone()))
        .bind(delivery_mode_as_str(&delivery_mode.clone()))
        .bind(currency.clone())
        .bind(price_amount)
        .bind(valid_days)
        .bind(download_limit)
        .bind(api_call_limit)
        .bind(api_rate_limit_per_minute)
        .bind(terms.clone())
        .bind(snapshot_hash)
        .bind(seller_user_id)
        .execute(&mut *tx)
        .await
        .map_err(map_asset_error)?;

        sqlx::query(
            r#"
            UPDATE sales_plans
            SET name=$2,
                description=$3,
                billing_model=$4::billing_model,
                license_scope=$5::license_scope,
                delivery_mode=$6::delivery_mode,
                currency=$7,
                price_amount=$8,
                valid_days=$9,
                download_limit=$10,
                api_call_limit=$11,
                api_rate_limit_per_minute=$12,
                min_purchase_quantity=$13,
                max_purchase_quantity=$14,
                terms=$15,
                active_version_no=$16,
                updated_by=$17,
                updated_at=NOW(),
                version=version+1
            WHERE id=$1
            "#,
        )
        .bind(sales_plan_id)
        .bind(name.trim())
        .bind(description.as_deref().map(str::trim))
        .bind(billing_model_as_str(&billing_model.clone()))
        .bind(license_scope_as_str(&license_scope.clone()))
        .bind(delivery_mode_as_str(&delivery_mode.clone()))
        .bind(currency.clone())
        .bind(price_amount)
        .bind(valid_days)
        .bind(download_limit)
        .bind(api_call_limit)
        .bind(api_rate_limit_per_minute)
        .bind(min_purchase_quantity)
        .bind(max_purchase_quantity)
        .bind(terms)
        .bind(next_version_no)
        .bind(seller_user_id)
        .execute(&mut *tx)
        .await
        .map_err(map_asset_error)?;

        let event_hash = format!(
            "{:x}",
            Sha256::digest(
                format!(
                    "{sales_plan_id}:{seller_user_id}:sales_plan.updated:{:?}",
                    request_id
                )
                .as_bytes()
            )
        );
        sqlx::query(
            r#"
            INSERT INTO listing_events (
                id, listing_id, sales_plan_id, actor_id, actor_role, action, from_status, to_status,
                comment, metadata, event_hash, request_id, correlation_id, created_at
            ) VALUES (
                $1, $2, $3, $4, 'seller', 'sales_plan.updated', NULL, NULL,
                NULL, '{}'::jsonb, $5, $6, $7, NOW()
            )
            "#,
        )
        .bind(Uuid::now_v7())
        .bind(listing_id)
        .bind(sales_plan_id)
        .bind(seller_user_id)
        .bind(event_hash.clone())
        .bind(optional_uuid_from_string(&request_id))
        .bind(optional_uuid_from_string(&correlation_id))
        .execute(&mut *tx)
        .await
        .map_err(map_asset_error)?;

        let audit_payload = serde_json::json!({
            "listing_id": listing_id,
            "sales_plan_id": sales_plan_id,
            "sales_plan_version_id": version_id,
            "asset_id": asset_id,
            "asset_version_id": asset_version_id,
            "from_status": serde_json::Value::Null,
            "to_status": serde_json::Value::Null,
            "price_amount": decimal_to_price_string(price_amount),
            "currency": currency,
            "billing_model": billing_model_as_str(&billing_model.clone()),
            "license_scope": license_scope_as_str(&license_scope.clone()),
            "delivery_mode": delivery_mode_as_str(&delivery_mode.clone()),
            "request_id": request_id,
            "correlation_id": correlation_id,
        });
        sqlx::query(
            r#"
            INSERT INTO audit_logs (
                id, actor_user_id, actor_role, action, resource_type, resource_id,
                request_id, correlation_id, payload, event_hash, created_at
            ) VALUES (
                $1, $2, 'seller', 'sales_plan.updated', 'sales_plan', $3,
                $4, $5, $6, $7, NOW()
            )
            "#,
        )
        .bind(Uuid::now_v7())
        .bind(seller_user_id)
        .bind(sales_plan_id)
        .bind(request_id.clone())
        .bind(correlation_id.clone())
        .bind(audit_payload)
        .bind(format!(
            "{:x}",
            Sha256::digest(
                format!(
                    "{sales_plan_id}:{seller_user_id}:sales_plan.updated.audit:{:?}",
                    request_id
                )
                .as_bytes()
            )
        ))
        .execute(&mut *tx)
        .await
        .map_err(map_asset_error)?;

        let outbox_payload = serde_json::json!({
            "event_id": Uuid::now_v7(),
            "event_type": "sales_plan.updated.v1",
            "schema_version": 1,
            "aggregate_type": "sales_plan",
            "aggregate_id": sales_plan_id,
            "actor_id": seller_user_id,
            "correlation_id": correlation_id,
            "causation_id": request_id,
            "occurred_at": OffsetDateTime::now_utc(),
            "payload": {
                "sales_plan_id": sales_plan_id,
                "sales_plan_version_id": version_id,
                "listing_id": listing_id,
                "seller_id": seller_user_id,
                "asset_id": asset_id,
                "asset_version_id": asset_version_id,
                "billing_model": billing_model_as_str(&billing_model),
                "license_scope": license_scope_as_str(&license_scope),
                "delivery_mode": delivery_mode_as_str(&delivery_mode),
                "currency": currency,
                "price_amount": decimal_to_price_string(price_amount),
                "status": status
            }
        });
        sqlx::query(
            r#"
            INSERT INTO outbox_events (
                id, event_type, event_version, subject, aggregate_type, aggregate_id, actor_user_id,
                correlation_id, causation_id, payload, metadata, status, max_attempts, next_attempt_at, occurred_at, created_at, updated_at
            ) VALUES (
                $1, 'sales_plan.updated.v1', 1, $2, 'sales_plan', $3, $4,
                $5, $6, $7, '{}'::jsonb, 'pending', 10, NOW(), NOW(), NOW(), NOW()
            )
            "#,
        )
        .bind(Uuid::now_v7())
        .bind(format!("hermes.{}.sales_plan.updated.v1", self.nats_environment))
        .bind(sales_plan_id)
        .bind(seller_user_id)
        .bind(correlation_id)
        .bind(optional_uuid_from_string(&request_id))
        .bind(outbox_payload)
        .execute(&mut *tx)
        .await
        .map_err(map_asset_error)?;

        let result = sqlx::query(
            r#"
            SELECT sp.*, spv.id AS active_version_id
            FROM sales_plans sp
            LEFT JOIN sales_plan_versions spv
              ON spv.sales_plan_id = sp.id
             AND spv.version_no = sp.active_version_no
            WHERE sp.id = $1
            LIMIT 1
            "#,
        )
        .bind(sales_plan_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(map_asset_error)?;

        tx.commit().await.map_err(map_asset_error)?;
        Ok(Some(row_to_sales_plan_summary(&result)?))
    }

    async fn change_sales_plan_status(
        &self,
        seller_user_id: Uuid,
        sales_plan_id: Uuid,
        to_status: SalesPlanStatus,
        request_id: Option<String>,
        correlation_id: Option<String>,
    ) -> AppAssetResult<Option<SalesPlanSummary>> {
        let request_id = normalize_optional_non_empty(request_id);
        let correlation_id =
            normalize_optional_non_empty(correlation_id).or_else(|| request_id.clone());
        let mut tx = self.pool.begin().await.map_err(map_asset_error)?;

        let current = sqlx::query("SELECT * FROM sales_plans WHERE id=$1 FOR UPDATE")
            .bind(sales_plan_id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(map_asset_error)?;
        let Some(current) = current else {
            tx.commit().await.map_err(map_asset_error)?;
            return Ok(None);
        };
        let seller_id: Uuid = current
            .try_get("seller_id")
            .map_err(|_| AppAssetError::Internal)?;
        if seller_id != seller_user_id {
            return Err(AppAssetError::Forbidden);
        }
        let from_status: SalesPlanStatus = current
            .try_get("status")
            .map_err(|_| AppAssetError::Internal)?;
        validate_sales_plan_transition(from_status.clone(), to_status.clone())?;
        let listing_id: Uuid = current
            .try_get("listing_id")
            .map_err(|_| AppAssetError::Internal)?;
        let listing_status: String =
            sqlx::query_scalar("SELECT status::text FROM listings WHERE id=$1 LIMIT 1")
                .bind(listing_id)
                .fetch_one(&mut *tx)
                .await
                .map_err(map_asset_error)?;
        if listing_status == "archived" || listing_status == "force_unlisted" {
            return Err(AppAssetError::Unprocessable(
                "listing does not allow sales plan activation".to_string(),
            ));
        }

        let to_status_str = sales_plan_status_as_str(&to_status.clone());
        let updated = sqlx::query(
            r#"
            UPDATE sales_plans
            SET status = $2::sales_plan_status,
                activated_at = CASE WHEN $2::text = 'active' THEN NOW() ELSE activated_at END,
                paused_at = CASE WHEN $2::text = 'paused' THEN NOW() ELSE paused_at END,
                archived_at = CASE WHEN $2::text = 'archived' THEN NOW() ELSE archived_at END,
                updated_by = $3,
                updated_at = NOW(),
                version = version + 1
            WHERE id = $1
            RETURNING *
            "#,
        )
        .bind(sales_plan_id)
        .bind(to_status_str)
        .bind(seller_user_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(map_asset_error)?;
        let asset_id: Uuid = updated
            .try_get("asset_id")
            .map_err(|_| AppAssetError::Internal)?;
        let asset_version_id: Uuid = updated
            .try_get("asset_version_id")
            .map_err(|_| AppAssetError::Internal)?;
        let active_version_no: i32 = updated
            .try_get("active_version_no")
            .map_err(|_| AppAssetError::Internal)?;
        let active_version_id: Option<Uuid> = sqlx::query_scalar(
            "SELECT id FROM sales_plan_versions WHERE sales_plan_id=$1 AND version_no=$2 LIMIT 1",
        )
        .bind(sales_plan_id)
        .bind(active_version_no)
        .fetch_optional(&mut *tx)
        .await
        .map_err(map_asset_error)?;
        let action = match to_status {
            SalesPlanStatus::Active => "sales_plan.activated",
            SalesPlanStatus::Paused => "sales_plan.paused",
            SalesPlanStatus::Archived => "sales_plan.archived",
            SalesPlanStatus::Draft => "sales_plan.updated",
        };
        let event_hash = format!(
            "{:x}",
            Sha256::digest(
                format!("{sales_plan_id}:{seller_user_id}:{action}:{:?}", request_id).as_bytes()
            )
        );
        sqlx::query(
            r#"
            INSERT INTO listing_events (
                id, listing_id, sales_plan_id, actor_id, actor_role, action, from_status, to_status,
                comment, metadata, event_hash, request_id, correlation_id, created_at
            ) VALUES (
                $1, $2, $3, $4, 'seller', $5, $6, $7,
                NULL, '{}'::jsonb, $8, $9, $10, NOW()
            )
            "#,
        )
        .bind(Uuid::now_v7())
        .bind(listing_id)
        .bind(sales_plan_id)
        .bind(seller_user_id)
        .bind(action)
        .bind(sales_plan_status_as_str(&from_status.clone()))
        .bind(to_status_str)
        .bind(event_hash.clone())
        .bind(optional_uuid_from_string(&request_id))
        .bind(optional_uuid_from_string(&correlation_id))
        .execute(&mut *tx)
        .await
        .map_err(map_asset_error)?;

        let billing_model: BillingModel = updated
            .try_get("billing_model")
            .map_err(|_| AppAssetError::Internal)?;
        let license_scope: LicenseScope = updated
            .try_get("license_scope")
            .map_err(|_| AppAssetError::Internal)?;
        let delivery_mode: DeliveryMode = updated
            .try_get("delivery_mode")
            .map_err(|_| AppAssetError::Internal)?;
        let currency: String = updated
            .try_get("currency")
            .map_err(|_| AppAssetError::Internal)?;
        let price_amount: Decimal = updated
            .try_get("price_amount")
            .map_err(|_| AppAssetError::Internal)?;
        let audit_payload = serde_json::json!({
            "listing_id": listing_id,
            "sales_plan_id": sales_plan_id,
            "sales_plan_version_id": active_version_id,
            "asset_id": asset_id,
            "asset_version_id": asset_version_id,
            "from_status": sales_plan_status_as_str(&from_status),
            "to_status": to_status_str,
            "price_amount": decimal_to_price_string(price_amount),
            "currency": currency,
            "billing_model": billing_model_as_str(&billing_model),
            "license_scope": license_scope_as_str(&license_scope),
            "delivery_mode": delivery_mode_as_str(&delivery_mode),
            "request_id": request_id,
            "correlation_id": correlation_id,
        });
        sqlx::query(
            r#"
            INSERT INTO audit_logs (
                id, actor_user_id, actor_role, action, resource_type, resource_id,
                request_id, correlation_id, payload, event_hash, created_at
            ) VALUES (
                $1, $2, 'seller', $3, 'sales_plan', $4,
                $5, $6, $7, $8, NOW()
            )
            "#,
        )
        .bind(Uuid::now_v7())
        .bind(seller_user_id)
        .bind(action)
        .bind(sales_plan_id)
        .bind(request_id.clone())
        .bind(correlation_id.clone())
        .bind(audit_payload)
        .bind(format!(
            "{:x}",
            Sha256::digest(
                format!(
                    "{sales_plan_id}:{seller_user_id}:{action}.audit:{:?}",
                    request_id
                )
                .as_bytes()
            )
        ))
        .execute(&mut *tx)
        .await
        .map_err(map_asset_error)?;

        let outbox_payload = serde_json::json!({
            "event_id": Uuid::now_v7(),
            "event_type": format!("{action}.v1"),
            "schema_version": 1,
            "aggregate_type": "sales_plan",
            "aggregate_id": sales_plan_id,
            "actor_id": seller_user_id,
            "correlation_id": correlation_id,
            "causation_id": request_id,
            "occurred_at": OffsetDateTime::now_utc(),
            "payload": {
                "sales_plan_id": sales_plan_id,
                "sales_plan_version_id": active_version_id,
                "listing_id": listing_id,
                "seller_id": seller_user_id,
                "asset_id": asset_id,
                "asset_version_id": asset_version_id,
                "billing_model": billing_model_as_str(&billing_model),
                "license_scope": license_scope_as_str(&license_scope),
                "delivery_mode": delivery_mode_as_str(&delivery_mode),
                "currency": currency,
                "price_amount": decimal_to_price_string(price_amount),
                "status": to_status_str
            }
        });
        sqlx::query(
            r#"
            INSERT INTO outbox_events (
                id, event_type, event_version, subject, aggregate_type, aggregate_id, actor_user_id,
                correlation_id, causation_id, payload, metadata, status, max_attempts, next_attempt_at, occurred_at, created_at, updated_at
            ) VALUES (
                $1, $2, 1, $3, 'sales_plan', $4, $5,
                $6, $7, $8, '{}'::jsonb, 'pending', 10, NOW(), NOW(), NOW(), NOW()
            )
            "#,
        )
        .bind(Uuid::now_v7())
        .bind(format!("{action}.v1"))
        .bind(format!("hermes.{}.{}.v1", self.nats_environment, action))
        .bind(sales_plan_id)
        .bind(seller_user_id)
        .bind(correlation_id)
        .bind(optional_uuid_from_string(&request_id))
        .bind(outbox_payload)
        .execute(&mut *tx)
        .await
        .map_err(map_asset_error)?;

        let result = sqlx::query(
            r#"
            SELECT sp.*, spv.id AS active_version_id
            FROM sales_plans sp
            LEFT JOIN sales_plan_versions spv
              ON spv.sales_plan_id = sp.id
             AND spv.version_no = sp.active_version_no
            WHERE sp.id = $1
            LIMIT 1
            "#,
        )
        .bind(sales_plan_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(map_asset_error)?;

        tx.commit().await.map_err(map_asset_error)?;
        Ok(Some(row_to_sales_plan_summary(&result)?))
    }

    async fn get_public_listing_by_id(
        &self,
        listing_id: Uuid,
    ) -> AppAssetResult<Option<ListingSummary>> {
        let row = sqlx::query(
            r#"
            SELECT *
            FROM listings
            WHERE id = $1
              AND status = 'active'
              AND visibility = 'public'
            LIMIT 1
            "#,
        )
        .bind(listing_id)
        .fetch_optional(&self.pool)
        .await
        .map_err(map_asset_error)?;
        row.as_ref().map(row_to_listing_summary).transpose()
    }

    async fn list_public_listing_sales_plans(
        &self,
        listing_id: Uuid,
    ) -> AppAssetResult<Vec<SalesPlanSummary>> {
        let rows = sqlx::query(
            r#"
            SELECT sp.*, spv.id AS active_version_id
            FROM sales_plans sp
            JOIN listings l ON l.id = sp.listing_id
            LEFT JOIN sales_plan_versions spv
              ON spv.sales_plan_id = sp.id
             AND spv.version_no = sp.active_version_no
            WHERE sp.listing_id = $1
              AND sp.status = 'active'
              AND l.status = 'active'
              AND l.visibility = 'public'
            ORDER BY sp.created_at DESC
            "#,
        )
        .bind(listing_id)
        .fetch_all(&self.pool)
        .await
        .map_err(map_asset_error)?;
        rows.iter().map(row_to_sales_plan_summary).collect()
    }

    async fn get_public_sales_plan_by_id(
        &self,
        sales_plan_id: Uuid,
    ) -> AppAssetResult<Option<SalesPlanSummary>> {
        let row = sqlx::query(
            r#"
            SELECT sp.*, spv.id AS active_version_id
            FROM sales_plans sp
            JOIN listings l ON l.id = sp.listing_id
            LEFT JOIN sales_plan_versions spv
              ON spv.sales_plan_id = sp.id
             AND spv.version_no = sp.active_version_no
            WHERE sp.id = $1
              AND sp.status = 'active'
              AND l.status = 'active'
              AND l.visibility = 'public'
            LIMIT 1
            "#,
        )
        .bind(sales_plan_id)
        .fetch_optional(&self.pool)
        .await
        .map_err(map_asset_error)?;
        row.as_ref().map(row_to_sales_plan_summary).transpose()
    }
}
