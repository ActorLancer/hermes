use std::sync::Arc;

use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::{
    AppAssetError, AppAssetResult, AssetEventPublisher, AssetFileSummary, AssetRepository,
    AssetSummary, AssetVersionSummary, CompleteAssetFileInput, CompleteUploadRequest,
    CreateAssetRequest, CreateAssetVersionRequest, CreateUploadUrlRequest, FileUploadedEventInput,
    IngestionJobSummary, NewAssetFileInput, NewAssetInput, NewAssetVersionInput, ObjectStorage,
    PublicAssetSummary, QualityProfileSummary, RejectReviewRequest, ReviewRecordSummary,
    TableSummary, UpdateAssetRequest, UploadUrlResponse,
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

        let sha256 = hash_minimal(&file.minio_object_key);
        let blake3 = blake3::hash(file.minio_object_key.as_bytes())
            .to_hex()
            .to_string();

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

        self.publisher
            .publish_file_uploaded(FileUploadedEventInput {
                file_id: updated.id,
                asset_id: updated.asset_id,
                version_id: updated.version_id,
                owner_user_id: updated.owner_user_id,
                minio_bucket: updated.minio_bucket.clone(),
                minio_object_key: updated.minio_object_key.clone(),
                minio_etag: updated.minio_etag.clone(),
                sha256: sha256.clone(),
            })
            .await?;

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
            .get_quality_profile(asset_id, version_id, tables[0].id)
            .await?;
        if quality.is_none() {
            return Err(AppAssetError::Unprocessable(
                "quality profile not yet generated".to_string(),
            ));
        }
        // 6. No fatal quality issue (overall_score > 0).
        if let Some(q) = &quality {
            if q.overall_score.unwrap_or(0.0) <= 0.0 {
                return Err(AppAssetError::Unprocessable(
                    "quality score is zero; check ingestion for fatal issues".to_string(),
                ));
            }
        }

        let review = self
            .repo
            .submit_review(owner_user_id, asset_id, version_id)
            .await?;
        self.publisher
            .publish_review_submitted(asset_id, version_id, owner_user_id)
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
        self.publisher
            .publish_review_approved(asset_id, version_id, reviewer_user_id)
            .await?;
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
        self.publisher
            .publish_review_rejected(asset_id, version_id, reviewer_user_id)
            .await?;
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

fn hash_minimal(s: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(s.as_bytes());
    hex::encode(hasher.finalize())
}
