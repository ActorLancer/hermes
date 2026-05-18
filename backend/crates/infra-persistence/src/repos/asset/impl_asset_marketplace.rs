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
