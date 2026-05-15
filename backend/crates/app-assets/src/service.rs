use std::sync::Arc;

use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::{
    AppAssetError, AppAssetResult, AssetEventPublisher, AssetFileSummary, AssetRepository,
    AssetSummary, AssetVersionSummary, CompleteAssetFileInput, CompleteUploadRequest,
    CreateAssetRequest, CreateAssetVersionRequest, CreateUploadUrlRequest, IngestionJobSummary,
    NewAssetFileInput, NewAssetInput, NewAssetVersionInput, ObjectStorage, PublicAssetSummary,
    QualityProfileSummary, RejectReviewRequest, ReviewRecordSummary, TableSummary,
    UpdateAssetRequest, UploadUrlResponse,
};

#[derive(Clone)]
pub struct AssetService {
    pub repo: Arc<dyn AssetRepository>,
    pub storage: Arc<dyn ObjectStorage>,
    pub publisher: Arc<dyn AssetEventPublisher>,
    pub raw_bucket: String,
    pub staging_bucket: String,
}

impl AssetService {
    pub async fn create_asset(
        &self,
        owner_user_id: Uuid,
        req: CreateAssetRequest,
    ) -> AppAssetResult<AssetSummary> {
        if req.title.trim().is_empty() || req.slug.trim().is_empty() {
            return Err(AppAssetError::InvalidInput(
                "title/slug are required".to_string(),
            ));
        }
        self.repo
            .create_asset(NewAssetInput {
                owner_user_id,
                title: req.title,
                slug: req.slug,
                description: req.description,
                category: req.category,
                tags: req.tags,
            })
            .await
    }

    pub async fn list_assets(&self, owner_user_id: Uuid) -> AppAssetResult<Vec<AssetSummary>> {
        self.repo.list_assets_by_owner(owner_user_id).await
    }

    pub async fn get_asset(
        &self,
        owner_user_id: Uuid,
        asset_id: Uuid,
    ) -> AppAssetResult<AssetSummary> {
        self.repo
            .get_asset_by_owner(owner_user_id, asset_id)
            .await?
            .ok_or(AppAssetError::NotFound)
    }

    pub async fn update_asset(
        &self,
        owner_user_id: Uuid,
        asset_id: Uuid,
        req: UpdateAssetRequest,
    ) -> AppAssetResult<AssetSummary> {
        self.repo
            .update_asset(
                owner_user_id,
                asset_id,
                req.title,
                req.description,
                req.category,
                req.tags,
            )
            .await?
            .ok_or(AppAssetError::NotFound)
    }

    pub async fn create_version(
        &self,
        owner_user_id: Uuid,
        asset_id: Uuid,
        req: CreateAssetVersionRequest,
    ) -> AppAssetResult<AssetVersionSummary> {
        let asset = self
            .repo
            .get_asset_by_owner(owner_user_id, asset_id)
            .await?
            .ok_or(AppAssetError::NotFound)?;
        self.repo
            .create_version(NewAssetVersionInput {
                asset_id: asset.id,
                created_by: owner_user_id,
                version_label: req.version_label,
            })
            .await
    }

    pub async fn list_versions(
        &self,
        owner_user_id: Uuid,
        asset_id: Uuid,
    ) -> AppAssetResult<Vec<AssetVersionSummary>> {
        self.repo.list_versions(owner_user_id, asset_id).await
    }

    pub async fn get_version(
        &self,
        owner_user_id: Uuid,
        asset_id: Uuid,
        version_id: Uuid,
    ) -> AppAssetResult<AssetVersionSummary> {
        self.repo
            .get_version(owner_user_id, asset_id, version_id)
            .await?
            .ok_or(AppAssetError::NotFound)
    }

    pub async fn create_upload_url(
        &self,
        owner_user_id: Uuid,
        asset_id: Uuid,
        version_id: Uuid,
        req: CreateUploadUrlRequest,
    ) -> AppAssetResult<UploadUrlResponse> {
        let _ = self
            .get_version(owner_user_id, asset_id, version_id)
            .await?;
        if req.original_filename.trim().is_empty() {
            return Err(AppAssetError::InvalidInput(
                "original_filename is required".to_string(),
            ));
        }

        let file_id = Uuid::now_v7();
        let safe_filename = sanitize_filename(&req.original_filename);
        let ext = std::path::Path::new(&safe_filename)
            .extension()
            .and_then(|s| s.to_str())
            .map(|s| s.to_ascii_lowercase());

        let object_key = format!(
            "tenant={owner_user_id}/asset={asset_id}/version={version_id}/file={file_id}/original/{safe_filename}"
        );

        let file = self
            .repo
            .create_file_for_upload(NewAssetFileInput {
                file_id,
                asset_id,
                version_id,
                owner_user_id,
                original_filename: req.original_filename,
                safe_filename,
                file_ext: ext,
                declared_mime: req.declared_mime.clone(),
                file_role: req.file_role.unwrap_or_else(|| "source".to_string()),
                minio_bucket: self.raw_bucket.clone(),
                minio_object_key: object_key.clone(),
            })
            .await?;

        let signed = self
            .storage
            .create_presigned_put(
                &self.raw_bucket,
                &object_key,
                req.declared_mime.as_deref(),
                900,
            )
            .await?;

        Ok(UploadUrlResponse {
            file_id: file.id,
            upload_url: signed.url,
            bucket: self.raw_bucket.clone(),
            object_key,
            expires_in: signed.expires_in,
            required_headers: signed.required_headers,
        })
    }

    pub async fn complete_upload(
        &self,
        owner_user_id: Uuid,
        asset_id: Uuid,
        version_id: Uuid,
        file_id: Uuid,
        req: CompleteUploadRequest,
    ) -> AppAssetResult<AssetFileSummary> {
        let file = self
            .repo
            .get_file_by_owner(owner_user_id, asset_id, version_id, file_id)
            .await?
            .ok_or(AppAssetError::NotFound)?;

        let head = self
            .storage
            .head_object(&file.minio_bucket, &file.minio_object_key)
            .await?;

        let file_bytes = self
            .storage
            .get_object(&file.minio_bucket, &file.minio_object_key)
            .await?;
        let sha256 = sha256_of_bytes(&file_bytes);
        let blake3 = blake3::hash(&file_bytes).to_hex().to_string();

        let updated = self
            .repo
            .complete_file(
                owner_user_id,
                CompleteAssetFileInput {
                    file_id,
                    etag: req.etag.or(head.etag),
                    size_bytes: head.size_bytes,
                    sha256: sha256.clone(),
                    blake3,
                    detected_mime: head.content_type,
                    detected_format: file.file_ext.clone(),
                },
            )
            .await?
            .ok_or(AppAssetError::NotFound)?;

        Ok(updated)
    }

    pub async fn list_files(
        &self,
        owner_user_id: Uuid,
        asset_id: Uuid,
        version_id: Uuid,
    ) -> AppAssetResult<Vec<AssetFileSummary>> {
        self.repo
            .list_files(owner_user_id, asset_id, version_id)
            .await
    }

    pub async fn list_ingestion_jobs(
        &self,
        owner_user_id: Uuid,
        asset_id: Uuid,
        version_id: Uuid,
    ) -> AppAssetResult<Vec<IngestionJobSummary>> {
        self.repo
            .list_ingestion_jobs(owner_user_id, asset_id, version_id)
            .await
    }

    pub async fn list_tables(
        &self,
        owner_user_id: Uuid,
        asset_id: Uuid,
        version_id: Uuid,
    ) -> AppAssetResult<Vec<TableSummary>> {
        self.repo
            .list_tables(owner_user_id, asset_id, version_id)
            .await
    }

    pub async fn get_table(
        &self,
        owner_user_id: Uuid,
        asset_id: Uuid,
        version_id: Uuid,
        table_id: Uuid,
    ) -> AppAssetResult<TableSummary> {
        self.repo
            .get_table(owner_user_id, asset_id, version_id, table_id)
            .await?
            .ok_or(AppAssetError::NotFound)
    }

    pub async fn get_quality_profile(
        &self,
        owner_user_id: Uuid,
        asset_id: Uuid,
        version_id: Uuid,
    ) -> AppAssetResult<QualityProfileSummary> {
        self.repo
            .get_quality_profile(owner_user_id, asset_id, version_id)
            .await?
            .ok_or(AppAssetError::NotFound)
    }

    pub async fn submit_review(
        &self,
        owner_user_id: Uuid,
        asset_id: Uuid,
        version_id: Uuid,
    ) -> AppAssetResult<ReviewRecordSummary> {
        // Pre-check validations required before submission (§13.2 of design doc):
        // 1. At least one source file.
        let files = self
            .repo
            .list_files(owner_user_id, asset_id, version_id)
            .await?;
        let source_files: Vec<_> = files.iter().filter(|f| f.file_role == "source").collect();
        if source_files.is_empty() {
            return Err(AppAssetError::Unprocessable(
                "at least one source file is required before review".to_string(),
            ));
        }
        // 2. All source files must have succeeded ingestion (or be explicitly skipped).
        for f in &source_files {
            if f.ingestion_status != "profiled" {
                return Err(AppAssetError::Unprocessable(format!(
                    "file {} ingestion not complete (status: {})",
                    f.original_filename, f.ingestion_status
                )));
            }
        }
        // 3. Asset title, description, category, tags must be complete.
        let asset = self
            .repo
            .get_asset_by_owner(owner_user_id, asset_id)
            .await?
            .ok_or(AppAssetError::NotFound)?;
        if asset.title.trim().is_empty() {
            return Err(AppAssetError::InvalidInput(
                "asset title must not be empty".to_string(),
            ));
        }
        if asset.description.as_deref().unwrap_or("").trim().is_empty() {
            return Err(AppAssetError::InvalidInput(
                "asset description must not be empty".to_string(),
            ));
        }
        if asset.category.as_deref().unwrap_or("").trim().is_empty() {
            return Err(AppAssetError::InvalidInput(
                "asset category must not be empty".to_string(),
            ));
        }
        // 4. At least one logical table must exist.
        let tables = self
            .repo
            .list_tables(owner_user_id, asset_id, version_id)
            .await?;
        if tables.is_empty() {
            return Err(AppAssetError::Unprocessable(
                "at least one logical table must exist before review".to_string(),
            ));
        }
        // 5. Quality profile must be generated for the first table.
        let quality = self
            .repo
            .get_quality_profile(owner_user_id, asset_id, version_id)
            .await?;
        if quality.is_none() {
            return Err(AppAssetError::Unprocessable(
                "quality profile not yet generated".to_string(),
            ));
        }
        // 6. No fatal quality issue (overall_score > 0).
        if let Some(q) = &quality
            && q.overall_score.unwrap_or(0.0) <= 0.0
        {
            return Err(AppAssetError::Unprocessable(
                "quality score is zero; check ingestion for fatal issues".to_string(),
            ));
        }

        let review = self
            .repo
            .submit_review(owner_user_id, asset_id, version_id)
            .await?;
        Ok(review)
    }

    pub async fn list_review_queue(&self) -> AppAssetResult<Vec<ReviewRecordSummary>> {
        self.repo.list_review_queue().await
    }

    pub async fn get_review(
        &self,
        asset_id: Uuid,
        version_id: Uuid,
    ) -> AppAssetResult<ReviewRecordSummary> {
        self.repo
            .get_review_record(asset_id, version_id)
            .await?
            .ok_or(AppAssetError::NotFound)
    }

    pub async fn approve_review(
        &self,
        reviewer_user_id: Uuid,
        asset_id: Uuid,
        version_id: Uuid,
    ) -> AppAssetResult<ReviewRecordSummary> {
        let out = self
            .repo
            .approve_review(reviewer_user_id, asset_id, version_id, None)
            .await?
            .ok_or(AppAssetError::NotFound)?;
        Ok(out)
    }

    pub async fn reject_review(
        &self,
        reviewer_user_id: Uuid,
        asset_id: Uuid,
        version_id: Uuid,
        req: RejectReviewRequest,
    ) -> AppAssetResult<ReviewRecordSummary> {
        if req.rejection_reason.trim().is_empty() {
            return Err(AppAssetError::InvalidInput(
                "rejection_reason is required".to_string(),
            ));
        }
        let out = self
            .repo
            .reject_review(
                reviewer_user_id,
                asset_id,
                version_id,
                req.review_comment,
                req.rejection_reason,
            )
            .await?
            .ok_or(AppAssetError::NotFound)?;
        Ok(out)
    }

    pub async fn suspend_asset(
        &self,
        reviewer_user_id: Uuid,
        asset_id: Uuid,
    ) -> AppAssetResult<AssetSummary> {
        self.repo
            .suspend_asset(reviewer_user_id, asset_id)
            .await?
            .ok_or(AppAssetError::NotFound)
    }

    pub async fn list_public_assets(&self) -> AppAssetResult<Vec<PublicAssetSummary>> {
        self.repo.list_public_assets().await
    }

    pub async fn get_public_asset(&self, slug: &str) -> AppAssetResult<PublicAssetSummary> {
        self.repo
            .get_asset_by_slug_public(slug)
            .await?
            .ok_or(AppAssetError::NotFound)
    }

    pub async fn get_public_quality_summary(
        &self,
        slug: &str,
    ) -> AppAssetResult<QualityProfileSummary> {
        self.repo
            .get_public_quality_summary(slug)
            .await?
            .ok_or(AppAssetError::NotFound)
    }

    pub async fn get_public_schema_summary(&self, slug: &str) -> AppAssetResult<Vec<TableSummary>> {
        self.repo
            .get_public_schema_summary(slug)
            .await?
            .ok_or(AppAssetError::NotFound)
    }
}

fn sanitize_filename(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        if ch.is_ascii_alphanumeric() || ch == '.' || ch == '-' || ch == '_' {
            out.push(ch);
        } else {
            out.push('_');
        }
    }
    let trimmed = out.trim_matches('_');
    if trimmed.is_empty() {
        "upload.bin".to_string()
    } else {
        trimmed.to_string()
    }
}

fn sha256_of_bytes(s: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(s);
    hex::encode(hasher.finalize())
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;
    use time::OffsetDateTime;

    use crate::{FileUploadedEventInput, PresignedUpload, StorageObjectHead};
    use async_trait::async_trait;

    use super::*;

    #[derive(Default)]
    struct RepoMock {
        quality_profile_call: Mutex<Option<(Uuid, Uuid, Uuid)>>,
    }

    fn now() -> OffsetDateTime {
        OffsetDateTime::now_utc()
    }

    fn mk_file(owner: Uuid, asset: Uuid, version: Uuid) -> AssetFileSummary {
        AssetFileSummary {
            id: Uuid::now_v7(),
            asset_id: asset,
            version_id: version,
            owner_user_id: owner,
            original_filename: "data.csv".to_string(),
            safe_filename: "data.csv".to_string(),
            file_ext: Some("csv".to_string()),
            declared_mime: Some("text/csv".to_string()),
            detected_mime: Some("text/csv".to_string()),
            detected_format: Some("csv".to_string()),
            file_role: "source".to_string(),
            size_bytes: Some(3),
            sha256: None,
            blake3: None,
            minio_bucket: "b".to_string(),
            minio_object_key: "k".to_string(),
            minio_etag: None,
            upload_status: "completed".to_string(),
            ingestion_status: "profiled".to_string(),
            created_at: now(),
            uploaded_at: Some(now()),
            completed_at: Some(now()),
        }
    }

    #[async_trait]
    impl AssetRepository for RepoMock {
        async fn create_asset(&self, _input: NewAssetInput) -> AppAssetResult<AssetSummary> {
            unreachable!()
        }
        async fn list_assets_by_owner(
            &self,
            _owner_user_id: Uuid,
        ) -> AppAssetResult<Vec<AssetSummary>> {
            unreachable!()
        }
        async fn get_asset_by_owner(
            &self,
            owner_user_id: Uuid,
            asset_id: Uuid,
        ) -> AppAssetResult<Option<AssetSummary>> {
            Ok(Some(AssetSummary {
                id: asset_id,
                owner_user_id,
                title: "t".to_string(),
                slug: "s".to_string(),
                description: Some("d".to_string()),
                category: Some("c".to_string()),
                tags: vec!["tag".to_string()],
                visibility: "private".to_string(),
                status: "profile_ready".to_string(),
                current_version_id: None,
                created_at: now(),
                updated_at: now(),
            }))
        }
        async fn get_asset_by_slug_public(
            &self,
            _slug: &str,
        ) -> AppAssetResult<Option<PublicAssetSummary>> {
            unreachable!()
        }
        async fn update_asset(
            &self,
            _owner_user_id: Uuid,
            _asset_id: Uuid,
            _title: Option<String>,
            _description: Option<String>,
            _category: Option<String>,
            _tags: Option<Vec<String>>,
        ) -> AppAssetResult<Option<AssetSummary>> {
            unreachable!()
        }
        async fn create_version(
            &self,
            _input: NewAssetVersionInput,
        ) -> AppAssetResult<AssetVersionSummary> {
            unreachable!()
        }
        async fn list_versions(
            &self,
            _owner_user_id: Uuid,
            _asset_id: Uuid,
        ) -> AppAssetResult<Vec<AssetVersionSummary>> {
            unreachable!()
        }
        async fn get_version(
            &self,
            _owner_user_id: Uuid,
            _asset_id: Uuid,
            _version_id: Uuid,
        ) -> AppAssetResult<Option<AssetVersionSummary>> {
            unreachable!()
        }
        async fn create_file_for_upload(
            &self,
            _input: NewAssetFileInput,
        ) -> AppAssetResult<AssetFileSummary> {
            unreachable!()
        }
        async fn get_file_by_owner(
            &self,
            _owner_user_id: Uuid,
            _asset_id: Uuid,
            _version_id: Uuid,
            _file_id: Uuid,
        ) -> AppAssetResult<Option<AssetFileSummary>> {
            unreachable!()
        }
        async fn complete_file(
            &self,
            _owner_user_id: Uuid,
            _input: CompleteAssetFileInput,
        ) -> AppAssetResult<Option<AssetFileSummary>> {
            unreachable!()
        }
        async fn list_files(
            &self,
            owner_user_id: Uuid,
            asset_id: Uuid,
            version_id: Uuid,
        ) -> AppAssetResult<Vec<AssetFileSummary>> {
            Ok(vec![mk_file(owner_user_id, asset_id, version_id)])
        }
        async fn list_ingestion_jobs(
            &self,
            _owner_user_id: Uuid,
            _asset_id: Uuid,
            _version_id: Uuid,
        ) -> AppAssetResult<Vec<IngestionJobSummary>> {
            unreachable!()
        }
        async fn list_tables(
            &self,
            _owner_user_id: Uuid,
            _asset_id: Uuid,
            _version_id: Uuid,
        ) -> AppAssetResult<Vec<TableSummary>> {
            Ok(vec![TableSummary {
                id: Uuid::now_v7(),
                table_name: "table".to_string(),
                display_name: Some("table".to_string()),
                row_count: Some(1),
                column_count: Some(1),
                schema_json: serde_json::json!([]),
            }])
        }
        async fn get_table(
            &self,
            _owner_user_id: Uuid,
            _asset_id: Uuid,
            _version_id: Uuid,
            _table_id: Uuid,
        ) -> AppAssetResult<Option<TableSummary>> {
            unreachable!()
        }
        async fn get_quality_profile(
            &self,
            owner_user_id: Uuid,
            asset_id: Uuid,
            version_id: Uuid,
        ) -> AppAssetResult<Option<QualityProfileSummary>> {
            *self.quality_profile_call.lock().expect("lock") =
                Some((owner_user_id, asset_id, version_id));
            Ok(Some(QualityProfileSummary {
                id: Uuid::now_v7(),
                table_id: Uuid::now_v7(),
                row_count: Some(1),
                column_count: Some(1),
                file_count: Some(1),
                parquet_size_bytes: Some(1),
                raw_size_bytes: Some(1),
                completeness_score: Some(1.0),
                uniqueness_score: Some(1.0),
                validity_score: Some(1.0),
                consistency_score: Some(1.0),
                overall_score: Some(1.0),
                profile_json: serde_json::json!({}),
                generated_at: now(),
            }))
        }
        async fn submit_review(
            &self,
            owner_user_id: Uuid,
            asset_id: Uuid,
            version_id: Uuid,
        ) -> AppAssetResult<ReviewRecordSummary> {
            Ok(ReviewRecordSummary {
                id: Uuid::now_v7(),
                asset_id,
                version_id,
                reviewer_user_id: owner_user_id,
                review_status: "submitted".to_string(),
                review_comment: None,
                rejection_reason: None,
                submitted_at: Some(now()),
                reviewed_at: None,
                created_at: now(),
            })
        }
        async fn list_review_queue(&self) -> AppAssetResult<Vec<ReviewRecordSummary>> {
            unreachable!()
        }
        async fn get_review_record(
            &self,
            _asset_id: Uuid,
            _version_id: Uuid,
        ) -> AppAssetResult<Option<ReviewRecordSummary>> {
            unreachable!()
        }
        async fn approve_review(
            &self,
            _reviewer_user_id: Uuid,
            _asset_id: Uuid,
            _version_id: Uuid,
            _comment: Option<String>,
        ) -> AppAssetResult<Option<ReviewRecordSummary>> {
            unreachable!()
        }
        async fn reject_review(
            &self,
            _reviewer_user_id: Uuid,
            _asset_id: Uuid,
            _version_id: Uuid,
            _comment: Option<String>,
            _rejection_reason: String,
        ) -> AppAssetResult<Option<ReviewRecordSummary>> {
            unreachable!()
        }
        async fn suspend_asset(
            &self,
            _reviewer_user_id: Uuid,
            _asset_id: Uuid,
        ) -> AppAssetResult<Option<AssetSummary>> {
            unreachable!()
        }
        async fn list_public_assets(&self) -> AppAssetResult<Vec<PublicAssetSummary>> {
            unreachable!()
        }
        async fn get_public_quality_summary(
            &self,
            _slug: &str,
        ) -> AppAssetResult<Option<QualityProfileSummary>> {
            unreachable!()
        }
        async fn get_public_schema_summary(
            &self,
            _slug: &str,
        ) -> AppAssetResult<Option<Vec<TableSummary>>> {
            unreachable!()
        }
    }

    struct StorageMock;
    #[async_trait]
    impl ObjectStorage for StorageMock {
        async fn create_presigned_put(
            &self,
            _bucket: &str,
            _key: &str,
            _content_type: Option<&str>,
            _expires_in_secs: u64,
        ) -> AppAssetResult<PresignedUpload> {
            unreachable!()
        }
        async fn head_object(
            &self,
            _bucket: &str,
            _key: &str,
        ) -> AppAssetResult<StorageObjectHead> {
            unreachable!()
        }
        async fn get_object(&self, _bucket: &str, _key: &str) -> AppAssetResult<Vec<u8>> {
            Ok(vec![])
        }
    }

    struct PublisherMock;
    #[async_trait]
    impl AssetEventPublisher for PublisherMock {
        async fn publish_file_uploaded(
            &self,
            _input: FileUploadedEventInput,
        ) -> AppAssetResult<()> {
            Ok(())
        }
        async fn publish_file_upload_completed(
            &self,
            _asset_id: Uuid,
            _version_id: Uuid,
            _file_id: Uuid,
        ) -> AppAssetResult<()> {
            Ok(())
        }
        async fn publish_ingestion_started(
            &self,
            _asset_id: Uuid,
            _version_id: Uuid,
            _file_id: Uuid,
        ) -> AppAssetResult<()> {
            Ok(())
        }
        async fn publish_ingestion_failed(
            &self,
            _asset_id: Uuid,
            _version_id: Uuid,
            _file_id: Uuid,
            _error_code: &str,
            _error_message: &str,
        ) -> AppAssetResult<()> {
            Ok(())
        }
        async fn publish_file_standardized(
            &self,
            _asset_id: Uuid,
            _version_id: Uuid,
            _table_id: Uuid,
            _schema_fingerprint: &str,
        ) -> AppAssetResult<()> {
            Ok(())
        }
        async fn publish_iceberg_table_registered(
            &self,
            _asset_id: Uuid,
            _version_id: Uuid,
            _table_id: Uuid,
        ) -> AppAssetResult<()> {
            Ok(())
        }
        async fn publish_review_submitted(
            &self,
            _asset_id: Uuid,
            _version_id: Uuid,
            _owner_user_id: Uuid,
        ) -> AppAssetResult<()> {
            Ok(())
        }
        async fn publish_review_approved(
            &self,
            _asset_id: Uuid,
            _version_id: Uuid,
            _reviewer_user_id: Uuid,
        ) -> AppAssetResult<()> {
            Ok(())
        }
        async fn publish_review_rejected(
            &self,
            _asset_id: Uuid,
            _version_id: Uuid,
            _reviewer_user_id: Uuid,
        ) -> AppAssetResult<()> {
            Ok(())
        }
    }

    #[tokio::test]
    async fn submit_review_queries_quality_with_owner_scope() {
        let repo = Arc::new(RepoMock::default());
        let svc = AssetService {
            repo: repo.clone(),
            storage: Arc::new(StorageMock),
            publisher: Arc::new(PublisherMock),
            raw_bucket: "raw".to_string(),
            staging_bucket: "staging".to_string(),
        };
        let owner = Uuid::now_v7();
        let asset = Uuid::now_v7();
        let version = Uuid::now_v7();

        let out = svc
            .submit_review(owner, asset, version)
            .await
            .expect("submit review");

        assert_eq!(out.asset_id, asset);
        assert_eq!(out.version_id, version);
        let quality_call = repo
            .quality_profile_call
            .lock()
            .expect("lock")
            .expect("called");
        assert_eq!(quality_call, (owner, asset, version));
    }
}
