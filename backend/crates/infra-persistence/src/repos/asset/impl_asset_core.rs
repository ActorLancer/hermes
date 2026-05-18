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

