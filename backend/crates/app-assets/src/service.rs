use std::sync::Arc;

use rust_decimal::Decimal;
use uuid::Uuid;

use crate::{
    AppAssetError, AppAssetResult, ApproveReviewRequest, AssetEventPublisher, AssetFileSummary,
    AssetRepository, AssetSummary, AssetVersionSummary, ChangeListingStatusRequest,
    CompleteAssetFileInput, CompleteUploadRequest, CreateAssetRequest, CreateAssetVersionRequest,
    CreateListingRequest, CreateSalesPlanRequest, CreateUploadUrlRequest, ForceUnlistRequest,
    IngestionJobSummary, ListListingsFilter, ListingEventSummary, ListingSummary,
    NewAssetFileInput, NewAssetInput, NewAssetVersionInput, ObjectStorage, PiiMode,
    PublicAssetSummary, QualityProfileSummary, RejectReviewRequest, RequestChangesReviewRequest,
    RestoreListingRequest, ReviewHistoryResponse, ReviewRecordSummary, ReviewStatusSummary,
    SalesPlanStatus, SalesPlanSummary, TableSummary, UpdateAssetRequest, UpdateListingRequest,
    UpdateSalesPlanRequest, UploadUrlResponse,
};

#[derive(Clone)]
pub struct AssetService {
    pub repo: Arc<dyn AssetRepository>,
    pub storage: Arc<dyn ObjectStorage>,
    pub publisher: Arc<dyn AssetEventPublisher>,
    pub raw_bucket: String,
    pub staging_bucket: String,
    pub pii_mode: PiiMode,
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

        let (sha256, blake3) =
            if let (Some(sha256), Some(blake3)) = (req.sha256.as_deref(), req.blake3.as_deref()) {
                (sha256.to_string(), blake3.to_string())
            } else {
                let (_, sha256, blake3) = self
                    .storage
                    .get_object_hashed(&file.minio_bucket, &file.minio_object_key)
                    .await?;
                (sha256, blake3)
            };

        let updated = self
            .repo
            .complete_file(
                owner_user_id,
                CompleteAssetFileInput {
                    file_id,
                    etag: req.etag.or(head.etag),
                    size_bytes: head.size_bytes,
                    sha256,
                    blake3,
                    detected_mime: head.content_type,
                    detected_format: file.file_ext.clone(),
                },
            )
            .await?
            .ok_or(AppAssetError::NotFound)?;

        let _ = self
            .publisher
            .publish_file_upload_completed(asset_id, version_id, file_id)
            .await;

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
        idempotency_key: Option<String>,
        request_id: Option<String>,
        correlation_id: Option<String>,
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
        if self.pii_mode == PiiMode::BlockHighRisk
            && let Some(q) = &quality
        {
            let has_high_risk = q
                .profile_json
                .get("pii_summary")
                .and_then(|v| v.get("has_high_risk"))
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            if has_high_risk {
                return Err(AppAssetError::Unprocessable(
                    "high-risk PII detected; submission blocked by policy".to_string(),
                ));
            }
        }

        let review = self
            .repo
            .submit_review(
                owner_user_id,
                asset_id,
                version_id,
                idempotency_key,
                request_id,
                correlation_id,
            )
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

    pub async fn get_review_by_request_id(
        &self,
        review_request_id: Uuid,
    ) -> AppAssetResult<ReviewRecordSummary> {
        self.repo
            .get_review_record_by_request_id(review_request_id)
            .await?
            .ok_or(AppAssetError::NotFound)
    }

    pub async fn start_review(
        &self,
        reviewer_user_id: Uuid,
        asset_id: Uuid,
        version_id: Uuid,
        request_id: Option<String>,
        correlation_id: Option<String>,
    ) -> AppAssetResult<ReviewRecordSummary> {
        self.repo
            .start_review(
                reviewer_user_id,
                asset_id,
                version_id,
                request_id,
                correlation_id,
            )
            .await?
            .ok_or(AppAssetError::NotFound)
    }

    pub async fn approve_review(
        &self,
        reviewer_user_id: Uuid,
        asset_id: Uuid,
        version_id: Uuid,
        req: ApproveReviewRequest,
        request_id: Option<String>,
        correlation_id: Option<String>,
    ) -> AppAssetResult<ReviewRecordSummary> {
        let out = self
            .repo
            .approve_review(
                reviewer_user_id,
                asset_id,
                version_id,
                req.comment,
                request_id,
                correlation_id,
            )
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
        request_id: Option<String>,
        correlation_id: Option<String>,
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
                request_id,
                correlation_id,
            )
            .await?
            .ok_or(AppAssetError::NotFound)?;
        Ok(out)
    }

    pub async fn request_changes_review(
        &self,
        reviewer_user_id: Uuid,
        asset_id: Uuid,
        version_id: Uuid,
        req: RequestChangesReviewRequest,
        request_id: Option<String>,
        correlation_id: Option<String>,
    ) -> AppAssetResult<ReviewRecordSummary> {
        if req.requirements.is_empty() {
            return Err(AppAssetError::InvalidInput(
                "requirements is required".to_string(),
            ));
        }
        if req
            .requirements
            .iter()
            .any(|item| item.field.trim().is_empty() || item.message.trim().is_empty())
        {
            return Err(AppAssetError::InvalidInput(
                "requirements entries must include non-empty field and message".to_string(),
            ));
        }
        if req
            .reason
            .as_deref()
            .is_some_and(|reason| reason.trim().is_empty())
        {
            return Err(AppAssetError::InvalidInput(
                "reason must not be blank when provided".to_string(),
            ));
        }
        let out = self
            .repo
            .request_changes_review(
                reviewer_user_id,
                asset_id,
                version_id,
                req.review_comment,
                req.reason,
                req.requirements,
                request_id,
                correlation_id,
            )
            .await?
            .ok_or(AppAssetError::NotFound)?;
        Ok(out)
    }

    pub async fn suspend_asset(
        &self,
        reviewer_user_id: Uuid,
        asset_id: Uuid,
        request_id: Option<String>,
        correlation_id: Option<String>,
    ) -> AppAssetResult<AssetSummary> {
        self.repo
            .suspend_asset(reviewer_user_id, asset_id, request_id, correlation_id)
            .await?
            .ok_or(AppAssetError::NotFound)
    }

    pub async fn get_review_status(
        &self,
        owner_user_id: Uuid,
        asset_id: Uuid,
    ) -> AppAssetResult<ReviewStatusSummary> {
        self.repo
            .get_review_status(owner_user_id, asset_id)
            .await?
            .ok_or(AppAssetError::NotFound)
    }

    pub async fn get_review_history(
        &self,
        owner_user_id: Uuid,
        asset_id: Uuid,
    ) -> AppAssetResult<ReviewHistoryResponse> {
        let items = self
            .repo
            .list_review_history(owner_user_id, asset_id)
            .await?;
        Ok(ReviewHistoryResponse { asset_id, items })
    }

    pub async fn cancel_review(
        &self,
        owner_user_id: Uuid,
        asset_id: Uuid,
        request_id: Option<String>,
        correlation_id: Option<String>,
    ) -> AppAssetResult<ReviewRecordSummary> {
        self.repo
            .cancel_review(owner_user_id, asset_id, request_id, correlation_id)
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

    pub async fn create_listing(
        &self,
        seller_user_id: Uuid,
        req: CreateListingRequest,
        idempotency_key: Option<String>,
        request_id: Option<String>,
        correlation_id: Option<String>,
    ) -> AppAssetResult<ListingSummary> {
        if req.title.trim().is_empty()
            || req.summary.trim().is_empty()
            || req.slug.trim().is_empty()
        {
            return Err(AppAssetError::InvalidInput(
                "title/summary/slug are required".to_string(),
            ));
        }
        self.repo
            .create_listing(
                seller_user_id,
                req,
                idempotency_key,
                request_id,
                correlation_id,
            )
            .await
    }

    pub async fn update_listing(
        &self,
        seller_user_id: Uuid,
        listing_id: Uuid,
        req: UpdateListingRequest,
        request_id: Option<String>,
        correlation_id: Option<String>,
    ) -> AppAssetResult<ListingSummary> {
        self.repo
            .update_listing(seller_user_id, listing_id, req, request_id, correlation_id)
            .await?
            .ok_or(AppAssetError::NotFound)
    }

    pub async fn list_seller_listings(
        &self,
        seller_user_id: Uuid,
        status: Option<String>,
        page: i64,
        page_size: i64,
    ) -> AppAssetResult<Vec<ListingSummary>> {
        self.repo
            .list_listings_for_seller(ListListingsFilter {
                seller_id: seller_user_id,
                status,
                page,
                page_size,
            })
            .await
    }

    pub async fn get_seller_listing(
        &self,
        seller_user_id: Uuid,
        listing_id: Uuid,
    ) -> AppAssetResult<ListingSummary> {
        self.repo
            .get_listing_for_seller(seller_user_id, listing_id)
            .await?
            .ok_or(AppAssetError::NotFound)
    }

    pub async fn publish_listing(
        &self,
        seller_user_id: Uuid,
        listing_id: Uuid,
        req: ChangeListingStatusRequest,
        request_id: Option<String>,
        correlation_id: Option<String>,
    ) -> AppAssetResult<ListingSummary> {
        self.repo
            .publish_listing(
                seller_user_id,
                listing_id,
                req.visibility,
                req.reason,
                request_id,
                correlation_id,
            )
            .await?
            .ok_or(AppAssetError::NotFound)
    }

    pub async fn pause_listing(
        &self,
        seller_user_id: Uuid,
        listing_id: Uuid,
        req: ChangeListingStatusRequest,
        request_id: Option<String>,
        correlation_id: Option<String>,
    ) -> AppAssetResult<ListingSummary> {
        self.repo
            .pause_listing(
                seller_user_id,
                listing_id,
                req.reason,
                request_id,
                correlation_id,
            )
            .await?
            .ok_or(AppAssetError::NotFound)
    }

    pub async fn archive_listing(
        &self,
        seller_user_id: Uuid,
        listing_id: Uuid,
        req: ChangeListingStatusRequest,
        request_id: Option<String>,
        correlation_id: Option<String>,
    ) -> AppAssetResult<ListingSummary> {
        self.repo
            .archive_listing(
                seller_user_id,
                listing_id,
                req.reason,
                request_id,
                correlation_id,
            )
            .await?
            .ok_or(AppAssetError::NotFound)
    }

    pub async fn list_admin_listings(
        &self,
        status: Option<String>,
        page: i64,
        page_size: i64,
    ) -> AppAssetResult<Vec<ListingSummary>> {
        self.repo
            .list_all_admin_listings(status, page, page_size)
            .await
    }

    pub async fn get_admin_listing(&self, listing_id: Uuid) -> AppAssetResult<ListingSummary> {
        self.repo
            .get_listing_admin(listing_id)
            .await?
            .ok_or(AppAssetError::NotFound)
    }

    pub async fn list_admin_listing_events(
        &self,
        listing_id: Uuid,
    ) -> AppAssetResult<Vec<ListingEventSummary>> {
        self.repo.list_listing_events_admin(listing_id).await
    }

    pub async fn force_unlist_listing(
        &self,
        admin_user_id: Uuid,
        listing_id: Uuid,
        req: ForceUnlistRequest,
        request_id: Option<String>,
        correlation_id: Option<String>,
    ) -> AppAssetResult<ListingSummary> {
        if req.reason.trim().is_empty() {
            return Err(AppAssetError::InvalidInput(
                "reason is required".to_string(),
            ));
        }
        self.repo
            .force_unlist_listing(
                admin_user_id,
                listing_id,
                req.reason,
                request_id,
                correlation_id,
            )
            .await?
            .ok_or(AppAssetError::NotFound)
    }

    pub async fn restore_listing(
        &self,
        admin_user_id: Uuid,
        listing_id: Uuid,
        req: RestoreListingRequest,
        request_id: Option<String>,
        correlation_id: Option<String>,
    ) -> AppAssetResult<ListingSummary> {
        self.repo
            .restore_listing(admin_user_id, listing_id, req, request_id, correlation_id)
            .await?
            .ok_or(AppAssetError::NotFound)
    }

    pub async fn create_sales_plan(
        &self,
        seller_user_id: Uuid,
        listing_id: Uuid,
        req: CreateSalesPlanRequest,
        idempotency_key: Option<String>,
        request_id: Option<String>,
        correlation_id: Option<String>,
    ) -> AppAssetResult<SalesPlanSummary> {
        self.validate_sales_plan_input(
            &req.currency,
            &req.price_amount,
            req.valid_days,
            req.download_limit,
            req.api_call_limit,
            req.api_rate_limit_per_minute,
        )?;
        self.repo
            .create_sales_plan(
                seller_user_id,
                listing_id,
                req,
                idempotency_key,
                request_id,
                correlation_id,
            )
            .await
    }

    pub async fn list_seller_sales_plans(
        &self,
        seller_user_id: Uuid,
        listing_id: Uuid,
    ) -> AppAssetResult<Vec<SalesPlanSummary>> {
        self.repo
            .list_sales_plans_for_listing_seller(seller_user_id, listing_id)
            .await
    }

    pub async fn update_sales_plan(
        &self,
        seller_user_id: Uuid,
        sales_plan_id: Uuid,
        req: UpdateSalesPlanRequest,
        request_id: Option<String>,
        correlation_id: Option<String>,
    ) -> AppAssetResult<SalesPlanSummary> {
        if let Some(currency) = req.currency.as_deref() {
            self.validate_currency(currency)?;
        }
        if let Some(price) = req.price_amount.as_deref() {
            self.parse_non_negative_decimal(price)?;
        }
        self.repo
            .update_sales_plan(
                seller_user_id,
                sales_plan_id,
                req,
                request_id,
                correlation_id,
            )
            .await?
            .ok_or(AppAssetError::NotFound)
    }

    pub async fn activate_sales_plan(
        &self,
        seller_user_id: Uuid,
        sales_plan_id: Uuid,
        request_id: Option<String>,
        correlation_id: Option<String>,
    ) -> AppAssetResult<SalesPlanSummary> {
        self.repo
            .change_sales_plan_status(
                seller_user_id,
                sales_plan_id,
                SalesPlanStatus::Active,
                request_id,
                correlation_id,
            )
            .await?
            .ok_or(AppAssetError::NotFound)
    }

    pub async fn pause_sales_plan(
        &self,
        seller_user_id: Uuid,
        sales_plan_id: Uuid,
        request_id: Option<String>,
        correlation_id: Option<String>,
    ) -> AppAssetResult<SalesPlanSummary> {
        self.repo
            .change_sales_plan_status(
                seller_user_id,
                sales_plan_id,
                SalesPlanStatus::Paused,
                request_id,
                correlation_id,
            )
            .await?
            .ok_or(AppAssetError::NotFound)
    }

    pub async fn archive_sales_plan(
        &self,
        seller_user_id: Uuid,
        sales_plan_id: Uuid,
        request_id: Option<String>,
        correlation_id: Option<String>,
    ) -> AppAssetResult<SalesPlanSummary> {
        self.repo
            .change_sales_plan_status(
                seller_user_id,
                sales_plan_id,
                SalesPlanStatus::Archived,
                request_id,
                correlation_id,
            )
            .await?
            .ok_or(AppAssetError::NotFound)
    }

    pub async fn get_public_listing(&self, listing_id: Uuid) -> AppAssetResult<ListingSummary> {
        self.repo
            .get_public_listing_by_id(listing_id)
            .await?
            .ok_or(AppAssetError::NotFound)
    }

    pub async fn get_public_listing_sales_plans(
        &self,
        listing_id: Uuid,
    ) -> AppAssetResult<Vec<SalesPlanSummary>> {
        self.repo.list_public_listing_sales_plans(listing_id).await
    }

    pub async fn get_public_sales_plan(
        &self,
        sales_plan_id: Uuid,
    ) -> AppAssetResult<SalesPlanSummary> {
        self.repo
            .get_public_sales_plan_by_id(sales_plan_id)
            .await?
            .ok_or(AppAssetError::NotFound)
    }

    fn validate_sales_plan_input(
        &self,
        currency: &str,
        price_amount: &str,
        valid_days: Option<i32>,
        download_limit: Option<i32>,
        api_call_limit: Option<i64>,
        api_rate_limit_per_minute: Option<i32>,
    ) -> AppAssetResult<()> {
        self.validate_currency(currency)?;
        self.parse_non_negative_decimal(price_amount)?;
        if valid_days.is_some_and(|x| x <= 0) {
            return Err(AppAssetError::InvalidInput(
                "valid_days must be > 0".to_string(),
            ));
        }
        if download_limit.is_some_and(|x| x < 0) {
            return Err(AppAssetError::InvalidInput(
                "download_limit must be >= 0".to_string(),
            ));
        }
        if api_call_limit.is_some_and(|x| x < 0) {
            return Err(AppAssetError::InvalidInput(
                "api_call_limit must be >= 0".to_string(),
            ));
        }
        if api_rate_limit_per_minute.is_some_and(|x| x < 0) {
            return Err(AppAssetError::InvalidInput(
                "api_rate_limit_per_minute must be >= 0".to_string(),
            ));
        }
        Ok(())
    }

    fn validate_currency(&self, currency: &str) -> AppAssetResult<()> {
        if currency.len() != 3 || currency != currency.to_ascii_uppercase() {
            return Err(AppAssetError::InvalidInput(
                "currency must be uppercase 3-char code".to_string(),
            ));
        }
        Ok(())
    }

    fn parse_non_negative_decimal(&self, s: &str) -> AppAssetResult<()> {
        let amount = s
            .parse::<Decimal>()
            .map_err(|_| AppAssetError::InvalidInput("invalid price_amount".to_string()))?;
        if amount.is_sign_negative() {
            return Err(AppAssetError::InvalidInput(
                "price_amount must be >= 0".to_string(),
            ));
        }
        Ok(())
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

#[cfg(test)]
mod tests {
    use std::sync::Mutex;
    use time::OffsetDateTime;

    use crate::{
        BillingModel, ChangeRequirementItem, DeliveryMode, FileUploadedEventInput, LicenseScope,
        PresignedUpload, ReviewHistoryItem, ReviewStatusCurrent, StorageObjectHead,
    };
    use async_trait::async_trait;

    use super::*;

    #[derive(Default)]
    struct RepoMock {
        quality_profile_call: Mutex<Option<(Uuid, Uuid, Uuid)>>,
        quality_profile_response: Mutex<Option<Option<QualityProfileSummary>>>,
        create_asset_called: Mutex<Option<(Uuid, CreateAssetRequest)>>,
        create_file_for_upload_error: Mutex<Option<AppAssetError>>,
        get_asset_by_owner_response: Mutex<Option<Option<AssetSummary>>>,
        get_asset_by_slug_response: Mutex<Option<Option<PublicAssetSummary>>>,
        approve_review_called: Mutex<Option<(Uuid, Uuid, Uuid, Option<String>)>>,
        reject_review_called: Mutex<Option<(Uuid, Uuid, Uuid, String)>>,
        list_public_assets_response: Mutex<Option<Vec<PublicAssetSummary>>>,
        list_files_response: Mutex<Option<Vec<AssetFileSummary>>>,
        list_tables_response: Mutex<Option<Vec<TableSummary>>>,
        get_file_by_owner_response: Mutex<Option<Option<AssetFileSummary>>>,
        complete_file_called: Mutex<Option<CompleteAssetFileInput>>,
    }

    fn now() -> OffsetDateTime {
        OffsetDateTime::now_utc()
    }

    fn mk_asset_summary(owner: Uuid, id: Uuid) -> AssetSummary {
        AssetSummary {
            id,
            owner_user_id: owner,
            title: "test asset".to_string(),
            slug: "test-asset".to_string(),
            description: Some("a test asset description".to_string()),
            category: Some("finance".to_string()),
            tags: vec!["test".to_string()],
            visibility: "private".to_string(),
            status: "profile_ready".to_string(),
            current_version_id: None,
            created_at: now(),
            updated_at: now(),
        }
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
        async fn create_asset(&self, input: NewAssetInput) -> AppAssetResult<AssetSummary> {
            let owner = input.owner_user_id;
            let req = CreateAssetRequest {
                title: input.title,
                slug: input.slug,
                description: input.description,
                category: input.category,
                tags: input.tags,
            };
            *self.create_asset_called.lock().expect("lock") = Some((owner, req));
            Ok(mk_asset_summary(owner, Uuid::now_v7()))
        }
        async fn list_assets_by_owner(&self, _: Uuid) -> AppAssetResult<Vec<AssetSummary>> {
            Ok(vec![])
        }
        async fn get_asset_by_owner(
            &self,
            owner_user_id: Uuid,
            asset_id: Uuid,
        ) -> AppAssetResult<Option<AssetSummary>> {
            let response = self
                .get_asset_by_owner_response
                .lock()
                .expect("lock")
                .take();
            if let Some(r) = response {
                return Ok(r);
            }
            Ok(Some(mk_asset_summary(owner_user_id, asset_id)))
        }
        async fn get_asset_by_slug_public(
            &self,
            _slug: &str,
        ) -> AppAssetResult<Option<PublicAssetSummary>> {
            Ok(self
                .get_asset_by_slug_response
                .lock()
                .expect("lock")
                .take()
                .unwrap_or_else(|| {
                    Some(PublicAssetSummary {
                        id: Uuid::now_v7(),
                        slug: "test-asset".to_string(),
                        title: "test asset".to_string(),
                        description: Some("desc".to_string()),
                        category: Some("finance".to_string()),
                        tags: vec!["test".to_string()],
                        version_no: Some(1),
                        approved_at: Some(now()),
                        quality_overall_score: Some(0.95),
                    })
                }))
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
            Ok(Some(mk_asset_summary(Uuid::now_v7(), Uuid::now_v7())))
        }
        async fn create_version(
            &self,
            _input: NewAssetVersionInput,
        ) -> AppAssetResult<AssetVersionSummary> {
            Ok(AssetVersionSummary {
                id: Uuid::now_v7(),
                asset_id: Uuid::now_v7(),
                version_no: 1,
                version_label: Some("v1".to_string()),
                status: "draft".to_string(),
                schema_fingerprint: None,
                content_fingerprint: None,
                raw_total_bytes: 0,
                parquet_total_bytes: 0,
                row_count: None,
                table_count: None,
                created_by: Uuid::now_v7(),
                created_at: now(),
                updated_at: now(),
            })
        }
        async fn list_versions(
            &self,
            _: Uuid,
            _: Uuid,
        ) -> AppAssetResult<Vec<AssetVersionSummary>> {
            Ok(vec![])
        }
        async fn get_version(
            &self,
            _: Uuid,
            _: Uuid,
            _: Uuid,
        ) -> AppAssetResult<Option<AssetVersionSummary>> {
            Ok(Some(AssetVersionSummary {
                id: Uuid::now_v7(),
                asset_id: Uuid::now_v7(),
                version_no: 1,
                version_label: Some("v1".to_string()),
                status: "draft".to_string(),
                schema_fingerprint: None,
                content_fingerprint: None,
                raw_total_bytes: 0,
                parquet_total_bytes: 0,
                row_count: None,
                table_count: None,
                created_by: Uuid::now_v7(),
                created_at: now(),
                updated_at: now(),
            }))
        }
        async fn create_file_for_upload(
            &self,
            _input: NewAssetFileInput,
        ) -> AppAssetResult<AssetFileSummary> {
            if let Some(err) = self
                .create_file_for_upload_error
                .lock()
                .expect("lock")
                .take()
            {
                return Err(err);
            }
            Ok(mk_file(Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7()))
        }
        async fn get_file_by_owner(
            &self,
            owner_user_id: Uuid,
            asset_id: Uuid,
            version_id: Uuid,
            _file_id: Uuid,
        ) -> AppAssetResult<Option<AssetFileSummary>> {
            let response = self.get_file_by_owner_response.lock().expect("lock").take();
            if let Some(r) = response {
                return Ok(r);
            }
            Ok(Some(mk_file(owner_user_id, asset_id, version_id)))
        }
        async fn complete_file(
            &self,
            _: Uuid,
            input: CompleteAssetFileInput,
        ) -> AppAssetResult<Option<AssetFileSummary>> {
            let sha256 = input.sha256.to_string();
            let blake3 = input.blake3.to_string();
            let etag = input.etag.clone();
            let size = input.size_bytes;
            let mime = input.detected_mime.clone();
            self.complete_file_called
                .lock()
                .expect("lock")
                .replace(input);
            let id = Uuid::now_v7();
            Ok(Some(AssetFileSummary {
                id,
                asset_id: Uuid::now_v7(),
                version_id: Uuid::now_v7(),
                owner_user_id: Uuid::now_v7(),
                original_filename: "data.csv".to_string(),
                safe_filename: "data.csv".to_string(),
                file_ext: Some("csv".to_string()),
                declared_mime: Some("text/csv".to_string()),
                detected_mime: mime,
                detected_format: Some("csv".to_string()),
                file_role: "source".to_string(),
                size_bytes: Some(size),
                sha256: Some(sha256),
                blake3: Some(blake3),
                minio_bucket: "b".to_string(),
                minio_object_key: "k".to_string(),
                minio_etag: etag,
                upload_status: "completed".to_string(),
                ingestion_status: "not_started".to_string(),
                created_at: now(),
                uploaded_at: Some(now()),
                completed_at: Some(now()),
            }))
        }
        async fn list_files(
            &self,
            owner_user_id: Uuid,
            asset_id: Uuid,
            version_id: Uuid,
        ) -> AppAssetResult<Vec<AssetFileSummary>> {
            let response = self.list_files_response.lock().expect("lock").take();
            if let Some(r) = response {
                return Ok(r);
            }
            Ok(vec![mk_file(owner_user_id, asset_id, version_id)])
        }
        async fn list_ingestion_jobs(
            &self,
            _: Uuid,
            _: Uuid,
            _: Uuid,
        ) -> AppAssetResult<Vec<IngestionJobSummary>> {
            Ok(vec![])
        }
        async fn list_tables(
            &self,
            _: Uuid,
            _: Uuid,
            _: Uuid,
        ) -> AppAssetResult<Vec<TableSummary>> {
            let response = self.list_tables_response.lock().expect("lock").take();
            if let Some(r) = response {
                return Ok(r);
            }
            Ok(vec![TableSummary {
                id: Uuid::now_v7(),
                table_name: "table".to_string(),
                display_name: Some("table".to_string()),
                row_count: Some(100),
                column_count: Some(5),
                schema_json: serde_json::json!([]),
            }])
        }
        async fn get_table(
            &self,
            _: Uuid,
            _: Uuid,
            _: Uuid,
            _: Uuid,
        ) -> AppAssetResult<Option<TableSummary>> {
            Ok(Some(TableSummary {
                id: Uuid::now_v7(),
                table_name: "table".to_string(),
                display_name: Some("table".to_string()),
                row_count: Some(100),
                column_count: Some(5),
                schema_json: serde_json::json!([]),
            }))
        }
        async fn get_quality_profile(
            &self,
            owner_user_id: Uuid,
            asset_id: Uuid,
            version_id: Uuid,
        ) -> AppAssetResult<Option<QualityProfileSummary>> {
            *self.quality_profile_call.lock().expect("lock") =
                Some((owner_user_id, asset_id, version_id));
            if let Some(response) = self.quality_profile_response.lock().expect("lock").take() {
                return Ok(response);
            }
            Ok(Some(QualityProfileSummary {
                id: Uuid::now_v7(),
                table_id: Uuid::now_v7(),
                row_count: Some(100),
                column_count: Some(5),
                file_count: Some(1),
                parquet_size_bytes: Some(1000),
                raw_size_bytes: Some(2000),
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
            _idempotency_key: Option<String>,
            _request_id: Option<String>,
            _correlation_id: Option<String>,
        ) -> AppAssetResult<ReviewRecordSummary> {
            Ok(ReviewRecordSummary {
                id: Uuid::now_v7(),
                asset_id,
                version_id,
                reviewer_user_id: owner_user_id,
                review_status: "pending_review".to_string(),
                review_comment: None,
                rejection_reason: None,
                submitted_at: Some(now()),
                reviewed_at: None,
                created_at: now(),
            })
        }
        async fn list_review_queue(&self) -> AppAssetResult<Vec<ReviewRecordSummary>> {
            Ok(vec![])
        }
        async fn get_review_record(
            &self,
            asset_id: Uuid,
            version_id: Uuid,
        ) -> AppAssetResult<Option<ReviewRecordSummary>> {
            Ok(Some(ReviewRecordSummary {
                id: Uuid::now_v7(),
                asset_id,
                version_id,
                reviewer_user_id: Uuid::now_v7(),
                review_status: "pending_review".to_string(),
                review_comment: None,
                rejection_reason: None,
                submitted_at: Some(now()),
                reviewed_at: None,
                created_at: now(),
            }))
        }
        async fn get_review_record_by_request_id(
            &self,
            _review_request_id: Uuid,
        ) -> AppAssetResult<Option<ReviewRecordSummary>> {
            Ok(Some(ReviewRecordSummary {
                id: Uuid::now_v7(),
                asset_id: Uuid::now_v7(),
                version_id: Uuid::now_v7(),
                reviewer_user_id: Uuid::now_v7(),
                review_status: "pending_review".to_string(),
                review_comment: None,
                rejection_reason: None,
                submitted_at: Some(now()),
                reviewed_at: None,
                created_at: now(),
            }))
        }
        async fn start_review(
            &self,
            _reviewer_user_id: Uuid,
            asset_id: Uuid,
            version_id: Uuid,
            _request_id: Option<String>,
            _correlation_id: Option<String>,
        ) -> AppAssetResult<Option<ReviewRecordSummary>> {
            Ok(Some(ReviewRecordSummary {
                id: Uuid::now_v7(),
                asset_id,
                version_id,
                reviewer_user_id: Uuid::now_v7(),
                review_status: "in_review".to_string(),
                review_comment: None,
                rejection_reason: None,
                submitted_at: Some(now()),
                reviewed_at: None,
                created_at: now(),
            }))
        }
        async fn approve_review(
            &self,
            reviewer_user_id: Uuid,
            asset_id: Uuid,
            version_id: Uuid,
            comment: Option<String>,
            _request_id: Option<String>,
            _correlation_id: Option<String>,
        ) -> AppAssetResult<Option<ReviewRecordSummary>> {
            *self.approve_review_called.lock().expect("lock") =
                Some((reviewer_user_id, asset_id, version_id, comment.clone()));
            Ok(Some(ReviewRecordSummary {
                id: Uuid::now_v7(),
                asset_id,
                version_id,
                reviewer_user_id,
                review_status: "approved".to_string(),
                review_comment: comment,
                rejection_reason: None,
                submitted_at: Some(now()),
                reviewed_at: Some(now()),
                created_at: now(),
            }))
        }
        async fn reject_review(
            &self,
            reviewer_user_id: Uuid,
            asset_id: Uuid,
            version_id: Uuid,
            comment: Option<String>,
            rejection_reason: String,
            _request_id: Option<String>,
            _correlation_id: Option<String>,
        ) -> AppAssetResult<Option<ReviewRecordSummary>> {
            *self.reject_review_called.lock().expect("lock") = Some((
                reviewer_user_id,
                asset_id,
                version_id,
                rejection_reason.clone(),
            ));
            Ok(Some(ReviewRecordSummary {
                id: Uuid::now_v7(),
                asset_id,
                version_id,
                reviewer_user_id,
                review_status: "rejected".to_string(),
                review_comment: comment,
                rejection_reason: Some(rejection_reason),
                submitted_at: Some(now()),
                reviewed_at: Some(now()),
                created_at: now(),
            }))
        }
        async fn request_changes_review(
            &self,
            reviewer_user_id: Uuid,
            asset_id: Uuid,
            version_id: Uuid,
            comment: Option<String>,
            reason: Option<String>,
            change_requirements: Vec<ChangeRequirementItem>,
            _request_id: Option<String>,
            _correlation_id: Option<String>,
        ) -> AppAssetResult<Option<ReviewRecordSummary>> {
            let first_requirement_message =
                change_requirements.first().map(|item| item.message.clone());
            Ok(Some(ReviewRecordSummary {
                id: Uuid::now_v7(),
                asset_id,
                version_id,
                reviewer_user_id,
                review_status: "changes_requested".to_string(),
                review_comment: reason.or(comment).or(first_requirement_message),
                rejection_reason: None,
                submitted_at: Some(now()),
                reviewed_at: Some(now()),
                created_at: now(),
            }))
        }
        async fn suspend_asset(
            &self,
            _: Uuid,
            asset_id: Uuid,
            _request_id: Option<String>,
            _correlation_id: Option<String>,
        ) -> AppAssetResult<Option<AssetSummary>> {
            Ok(Some(mk_asset_summary(Uuid::now_v7(), asset_id)))
        }
        async fn get_review_status(
            &self,
            _owner_user_id: Uuid,
            asset_id: Uuid,
        ) -> AppAssetResult<Option<ReviewStatusSummary>> {
            Ok(Some(ReviewStatusSummary {
                asset_id,
                asset_status: "pending_review".to_string(),
                review_status: Some("pending_review".to_string()),
                review_version: 1,
                current_review: Some(ReviewStatusCurrent {
                    review_request_id: Uuid::now_v7(),
                    status: "pending_review".to_string(),
                    review_round: 1,
                    submitted_at: now(),
                    reviewer_id: None,
                    decided_at: None,
                    decision_reason: None,
                }),
            }))
        }
        async fn list_review_history(
            &self,
            _owner_user_id: Uuid,
            _asset_id: Uuid,
        ) -> AppAssetResult<Vec<ReviewHistoryItem>> {
            Ok(vec![ReviewHistoryItem {
                review_request_id: Uuid::now_v7(),
                review_round: 1,
                status: "pending_review".to_string(),
                submitted_at: now(),
                decided_at: None,
                decision_reason: None,
            }])
        }
        async fn cancel_review(
            &self,
            _owner_user_id: Uuid,
            asset_id: Uuid,
            _request_id: Option<String>,
            _correlation_id: Option<String>,
        ) -> AppAssetResult<Option<ReviewRecordSummary>> {
            Ok(Some(ReviewRecordSummary {
                id: Uuid::now_v7(),
                asset_id,
                version_id: Uuid::now_v7(),
                reviewer_user_id: Uuid::now_v7(),
                review_status: "cancelled".to_string(),
                review_comment: Some("cancelled by seller".to_string()),
                rejection_reason: None,
                submitted_at: Some(now()),
                reviewed_at: Some(now()),
                created_at: now(),
            }))
        }
        async fn list_public_assets(&self) -> AppAssetResult<Vec<PublicAssetSummary>> {
            Ok(self
                .list_public_assets_response
                .lock()
                .expect("lock")
                .take()
                .unwrap_or_default())
        }
        async fn get_public_quality_summary(
            &self,
            _slug: &str,
        ) -> AppAssetResult<Option<QualityProfileSummary>> {
            Ok(Some(QualityProfileSummary {
                id: Uuid::now_v7(),
                table_id: Uuid::now_v7(),
                row_count: Some(100),
                column_count: Some(5),
                file_count: Some(1),
                parquet_size_bytes: Some(1000),
                raw_size_bytes: Some(2000),
                completeness_score: Some(1.0),
                uniqueness_score: Some(1.0),
                validity_score: Some(1.0),
                consistency_score: Some(1.0),
                overall_score: Some(0.95),
                profile_json: serde_json::json!({}),
                generated_at: now(),
            }))
        }
        async fn get_public_schema_summary(
            &self,
            _slug: &str,
        ) -> AppAssetResult<Option<Vec<TableSummary>>> {
            Ok(Some(vec![TableSummary {
                id: Uuid::now_v7(),
                table_name: "table".to_string(),
                display_name: Some("table".to_string()),
                row_count: Some(100),
                column_count: Some(5),
                schema_json: serde_json::json!([]),
            }]))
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
            Ok(PresignedUpload {
                url: "https://minio.example.com/upload".to_string(),
                expires_in: 900,
                required_headers: serde_json::json!({}),
            })
        }
        async fn head_object(
            &self,
            _bucket: &str,
            _key: &str,
        ) -> AppAssetResult<StorageObjectHead> {
            Ok(StorageObjectHead {
                etag: Some("abc123".to_string()),
                size_bytes: 100,
                content_type: Some("text/csv".to_string()),
            })
        }
        async fn get_object(&self, _bucket: &str, _key: &str) -> AppAssetResult<Vec<u8>> {
            Ok(b"col1,col2\n1,hello\n2,world\n".to_vec())
        }
        async fn get_object_hashed(
            &self,
            _bucket: &str,
            _key: &str,
        ) -> AppAssetResult<(Vec<u8>, String, String)> {
            let data = b"col1,col2\n1,hello\n2,world\n".to_vec();
            let sha256 = "a1b2c3d4e5f6".to_string();
            let blake3 = "f6e5d4c3b2a1".to_string();
            Ok((data, sha256, blake3))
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
            _: Uuid,
            _: Uuid,
            _: Uuid,
        ) -> AppAssetResult<()> {
            Ok(())
        }
        async fn publish_ingestion_started(&self, _: Uuid, _: Uuid, _: Uuid) -> AppAssetResult<()> {
            Ok(())
        }
        async fn publish_ingestion_failed(
            &self,
            _: Uuid,
            _: Uuid,
            _: Uuid,
            _: &str,
            _: &str,
        ) -> AppAssetResult<()> {
            Ok(())
        }
        async fn publish_file_standardized(
            &self,
            _: Uuid,
            _: Uuid,
            _: Uuid,
            _: &str,
        ) -> AppAssetResult<()> {
            Ok(())
        }
        async fn publish_iceberg_table_registered(
            &self,
            _: Uuid,
            _: Uuid,
            _: Uuid,
        ) -> AppAssetResult<()> {
            Ok(())
        }
        async fn publish_review_submitted(&self, _: Uuid, _: Uuid, _: Uuid) -> AppAssetResult<()> {
            Ok(())
        }
        async fn publish_review_approved(&self, _: Uuid, _: Uuid, _: Uuid) -> AppAssetResult<()> {
            Ok(())
        }
        async fn publish_review_rejected(&self, _: Uuid, _: Uuid, _: Uuid) -> AppAssetResult<()> {
            Ok(())
        }
    }

    #[derive(Default)]
    struct PublisherMockV2 {
        file_upload_completed_called: Mutex<Option<(Uuid, Uuid, Uuid)>>,
    }

    #[async_trait]
    impl AssetEventPublisher for PublisherMockV2 {
        async fn publish_file_uploaded(
            &self,
            _input: FileUploadedEventInput,
        ) -> AppAssetResult<()> {
            Ok(())
        }
        async fn publish_file_upload_completed(
            &self,
            asset_id: Uuid,
            version_id: Uuid,
            file_id: Uuid,
        ) -> AppAssetResult<()> {
            *self.file_upload_completed_called.lock().expect("lock") =
                Some((asset_id, version_id, file_id));
            Ok(())
        }
        async fn publish_ingestion_started(&self, _: Uuid, _: Uuid, _: Uuid) -> AppAssetResult<()> {
            Ok(())
        }
        async fn publish_ingestion_failed(
            &self,
            _: Uuid,
            _: Uuid,
            _: Uuid,
            _: &str,
            _: &str,
        ) -> AppAssetResult<()> {
            Ok(())
        }
        async fn publish_file_standardized(
            &self,
            _: Uuid,
            _: Uuid,
            _: Uuid,
            _: &str,
        ) -> AppAssetResult<()> {
            Ok(())
        }
        async fn publish_iceberg_table_registered(
            &self,
            _: Uuid,
            _: Uuid,
            _: Uuid,
        ) -> AppAssetResult<()> {
            Ok(())
        }
        async fn publish_review_submitted(&self, _: Uuid, _: Uuid, _: Uuid) -> AppAssetResult<()> {
            Ok(())
        }
        async fn publish_review_approved(&self, _: Uuid, _: Uuid, _: Uuid) -> AppAssetResult<()> {
            Ok(())
        }
        async fn publish_review_rejected(&self, _: Uuid, _: Uuid, _: Uuid) -> AppAssetResult<()> {
            Ok(())
        }
    }

    fn svc(repo: Arc<RepoMock>) -> AssetService {
        AssetService {
            repo: repo.clone(),
            storage: Arc::new(StorageMock),
            publisher: Arc::new(PublisherMock),
            raw_bucket: "hermes-raw".to_string(),
            staging_bucket: "hermes-staging".to_string(),
            pii_mode: PiiMode::MarkOnly,
        }
    }

    fn svc_v2(repo: Arc<RepoMock>) -> (AssetService, Arc<PublisherMockV2>) {
        let publisher = Arc::new(PublisherMockV2::default());
        let svc = AssetService {
            repo: repo.clone(),
            storage: Arc::new(StorageMock),
            publisher: publisher.clone(),
            raw_bucket: "hermes-raw".to_string(),
            staging_bucket: "hermes-staging".to_string(),
            pii_mode: PiiMode::MarkOnly,
        };
        (svc, publisher)
    }

    #[tokio::test]
    async fn create_asset_rejects_empty_title() {
        let svc = svc(Arc::new(RepoMock::default()));
        let err = svc
            .create_asset(
                Uuid::now_v7(),
                CreateAssetRequest {
                    title: "  ".to_string(),
                    slug: "test".to_string(),
                    description: Some("desc".to_string()),
                    category: Some("c".to_string()),
                    tags: vec![],
                },
            )
            .await
            .expect_err("empty title should fail");
        assert!(matches!(err, AppAssetError::InvalidInput(_)));
    }

    #[tokio::test]
    async fn create_asset_rejects_empty_slug() {
        let svc = svc(Arc::new(RepoMock::default()));
        let err = svc
            .create_asset(
                Uuid::now_v7(),
                CreateAssetRequest {
                    title: "T".to_string(),
                    slug: "".to_string(),
                    description: Some("desc".to_string()),
                    category: Some("c".to_string()),
                    tags: vec![],
                },
            )
            .await
            .expect_err("empty slug should fail");
        assert!(matches!(err, AppAssetError::InvalidInput(_)));
    }

    #[tokio::test]
    async fn create_asset_delegates_to_repo_with_correct_params() {
        let repo = Arc::new(RepoMock::default());
        let svc = svc(repo.clone());
        let owner = Uuid::now_v7();
        let out = svc
            .create_asset(
                owner,
                CreateAssetRequest {
                    title: "My Dataset".to_string(),
                    slug: "my-dataset".to_string(),
                    description: Some("desc".to_string()),
                    category: Some("finance".to_string()),
                    tags: vec!["tag1".to_string()],
                },
            )
            .await
            .expect("create asset");
        assert_eq!(out.owner_user_id, owner);
        let call = repo
            .create_asset_called
            .lock()
            .expect("lock")
            .take()
            .expect("called");
        assert_eq!(call.0, owner);
        assert_eq!(call.1.title, "My Dataset");
        assert_eq!(call.1.slug, "my-dataset");
    }

    #[tokio::test]
    async fn get_asset_returns_not_found_for_none_response() {
        let repo = Arc::new(RepoMock::default());
        repo.get_asset_by_owner_response
            .lock()
            .expect("lock")
            .replace(None);
        let svc = svc(repo);
        let err = svc
            .get_asset(Uuid::now_v7(), Uuid::now_v7())
            .await
            .expect_err("none should be NotFound");
        assert!(matches!(err, AppAssetError::NotFound));
    }

    #[tokio::test]
    async fn submit_review_queries_quality_with_owner_scope() {
        let repo = Arc::new(RepoMock::default());
        let svc = svc(repo.clone());
        let owner = Uuid::now_v7();
        let asset = Uuid::now_v7();
        let version = Uuid::now_v7();
        let out = svc
            .submit_review(owner, asset, version, None, None, None)
            .await
            .expect("submit review");
        assert_eq!(out.asset_id, asset);
        assert_eq!(out.version_id, version);
        assert_eq!(out.review_status, "pending_review");
        let quality_call = repo
            .quality_profile_call
            .lock()
            .expect("lock")
            .expect("called");
        assert_eq!(quality_call, (owner, asset, version));
    }

    #[tokio::test]
    async fn submit_review_blocks_when_pii_high_risk_in_block_mode() {
        let repo = Arc::new(RepoMock::default());
        repo.quality_profile_response
            .lock()
            .expect("lock")
            .replace(Some(QualityProfileSummary {
                id: Uuid::now_v7(),
                table_id: Uuid::now_v7(),
                row_count: Some(100),
                column_count: Some(3),
                file_count: Some(1),
                parquet_size_bytes: Some(100),
                raw_size_bytes: Some(200),
                completeness_score: Some(1.0),
                uniqueness_score: Some(1.0),
                validity_score: Some(1.0),
                consistency_score: Some(1.0),
                overall_score: Some(0.9),
                profile_json: serde_json::json!({
                    "pii_summary": {
                        "has_high_risk": true
                    }
                }),
                generated_at: now(),
            }));
        let mut service = svc(repo);
        service.pii_mode = PiiMode::BlockHighRisk;
        let err = service
            .submit_review(
                Uuid::now_v7(),
                Uuid::now_v7(),
                Uuid::now_v7(),
                None,
                None,
                None,
            )
            .await
            .expect_err("high risk pii should be blocked");
        assert!(matches!(err, AppAssetError::Unprocessable(_)));
    }

    #[tokio::test]
    async fn submit_review_rejects_when_no_source_files() {
        let repo = Arc::new(RepoMock::default());
        repo.list_files_response
            .lock()
            .expect("lock")
            .replace(vec![]);
        let svc = svc(repo);
        let err = svc
            .submit_review(
                Uuid::now_v7(),
                Uuid::now_v7(),
                Uuid::now_v7(),
                None,
                None,
                None,
            )
            .await
            .expect_err("no source files should fail");
        assert!(matches!(err, AppAssetError::Unprocessable(_)));
    }

    #[tokio::test]
    async fn approve_review_delegates_with_correct_params() {
        let repo = Arc::new(RepoMock::default());
        let svc = svc(repo.clone());
        let reviewer = Uuid::now_v7();
        let asset = Uuid::now_v7();
        let version = Uuid::now_v7();
        let out = svc
            .approve_review(
                reviewer,
                asset,
                version,
                ApproveReviewRequest { comment: None },
                None,
                None,
            )
            .await
            .expect("approve review");
        assert_eq!(out.review_status, "approved");
        assert_eq!(out.reviewer_user_id, reviewer);
        let call = repo
            .approve_review_called
            .lock()
            .expect("lock")
            .take()
            .expect("called");
        assert_eq!(call, (reviewer, asset, version, None));
    }

    #[tokio::test]
    async fn reject_review_requires_non_empty_reason() {
        let svc = svc(Arc::new(RepoMock::default()));
        let err = svc
            .reject_review(
                Uuid::now_v7(),
                Uuid::now_v7(),
                Uuid::now_v7(),
                RejectReviewRequest {
                    review_comment: None,
                    rejection_reason: "  ".to_string(),
                },
                None,
                None,
            )
            .await
            .expect_err("blank reason should fail");
        assert!(matches!(err, AppAssetError::InvalidInput(_)));
    }

    #[tokio::test]
    async fn reject_review_delegates_with_reason() {
        let repo = Arc::new(RepoMock::default());
        let svc = svc(repo.clone());
        let reviewer = Uuid::now_v7();
        let asset = Uuid::now_v7();
        let version = Uuid::now_v7();
        let out = svc
            .reject_review(
                reviewer,
                asset,
                version,
                RejectReviewRequest {
                    review_comment: Some("needs work".to_string()),
                    rejection_reason: "incomplete data".to_string(),
                },
                None,
                None,
            )
            .await
            .expect("reject review");
        assert_eq!(out.review_status, "rejected");
        assert_eq!(out.rejection_reason, Some("incomplete data".to_string()));
        let call = repo
            .reject_review_called
            .lock()
            .expect("lock")
            .take()
            .expect("called");
        assert_eq!(call.3, "incomplete data");
    }

    #[tokio::test]
    async fn request_changes_requires_non_empty_requirements() {
        let svc = svc(Arc::new(RepoMock::default()));
        let err = svc
            .request_changes_review(
                Uuid::now_v7(),
                Uuid::now_v7(),
                Uuid::now_v7(),
                RequestChangesReviewRequest {
                    review_comment: None,
                    reason: None,
                    requirements: vec![],
                },
                None,
                None,
            )
            .await
            .expect_err("blank requirements should fail");
        assert!(matches!(err, AppAssetError::InvalidInput(_)));
    }

    #[tokio::test]
    async fn request_changes_returns_changes_requested_status() {
        let svc = svc(Arc::new(RepoMock::default()));
        let out = svc
            .request_changes_review(
                Uuid::now_v7(),
                Uuid::now_v7(),
                Uuid::now_v7(),
                RequestChangesReviewRequest {
                    review_comment: Some("please revise".to_string()),
                    reason: Some("quality checks failed".to_string()),
                    requirements: vec![ChangeRequirementItem {
                        field: "quality.null_policy".to_string(),
                        message: "missing null policy".to_string(),
                    }],
                },
                None,
                None,
            )
            .await
            .expect("request changes");
        assert_eq!(out.review_status, "changes_requested");
        assert_eq!(
            out.review_comment,
            Some("quality checks failed".to_string())
        );
    }

    #[tokio::test]
    async fn request_changes_requires_non_empty_requirement_fields() {
        let svc = svc(Arc::new(RepoMock::default()));
        let err = svc
            .request_changes_review(
                Uuid::now_v7(),
                Uuid::now_v7(),
                Uuid::now_v7(),
                RequestChangesReviewRequest {
                    review_comment: None,
                    reason: Some("please revise metadata".to_string()),
                    requirements: vec![ChangeRequirementItem {
                        field: "  ".to_string(),
                        message: "provide data source details".to_string(),
                    }],
                },
                None,
                None,
            )
            .await
            .expect_err("blank requirement field should fail");
        assert!(matches!(err, AppAssetError::InvalidInput(_)));
    }

    #[tokio::test]
    async fn request_changes_rejects_blank_reason_when_provided() {
        let svc = svc(Arc::new(RepoMock::default()));
        let err = svc
            .request_changes_review(
                Uuid::now_v7(),
                Uuid::now_v7(),
                Uuid::now_v7(),
                RequestChangesReviewRequest {
                    review_comment: None,
                    reason: Some("   ".to_string()),
                    requirements: vec![ChangeRequirementItem {
                        field: "metadata.description".to_string(),
                        message: "provide data source details".to_string(),
                    }],
                },
                None,
                None,
            )
            .await
            .expect_err("blank reason should fail");
        assert!(matches!(err, AppAssetError::InvalidInput(_)));
    }

    #[tokio::test]
    async fn get_public_asset_returns_not_found_when_none() {
        let repo = Arc::new(RepoMock::default());
        repo.get_asset_by_slug_response
            .lock()
            .expect("lock")
            .replace(None);
        let svc = svc(repo);
        let err = svc
            .get_public_asset("no-such-slug")
            .await
            .expect_err("none should be NotFound");
        assert!(matches!(err, AppAssetError::NotFound));
    }

    #[tokio::test]
    async fn get_public_asset_returns_summary() {
        let svc = svc(Arc::new(RepoMock::default()));
        let out = svc
            .get_public_asset("test-asset")
            .await
            .expect("get public asset");
        assert_eq!(out.slug, "test-asset");
        assert_eq!(out.title, "test asset");
        assert!(out.quality_overall_score.is_some());
    }

    #[tokio::test]
    async fn list_public_assets_delegates_to_repo() {
        let repo = Arc::new(RepoMock::default());
        repo.list_public_assets_response
            .lock()
            .expect("lock")
            .replace(vec![
                PublicAssetSummary {
                    id: Uuid::now_v7(),
                    slug: "a".to_string(),
                    title: "A".to_string(),
                    description: Some("desc a".to_string()),
                    category: Some("c".to_string()),
                    tags: vec![],
                    version_no: Some(1),
                    approved_at: Some(now()),
                    quality_overall_score: Some(0.8),
                },
                PublicAssetSummary {
                    id: Uuid::now_v7(),
                    slug: "b".to_string(),
                    title: "B".to_string(),
                    description: Some("desc b".to_string()),
                    category: Some("c".to_string()),
                    tags: vec![],
                    version_no: Some(1),
                    approved_at: Some(now()),
                    quality_overall_score: Some(0.9),
                },
            ]);
        let svc = svc(repo);
        let out = svc.list_public_assets().await.expect("list public");
        assert_eq!(out.len(), 2);
    }

    #[tokio::test]
    async fn create_upload_url_requires_filename() {
        let svc = svc(Arc::new(RepoMock::default()));
        let err = svc
            .create_upload_url(
                Uuid::now_v7(),
                Uuid::now_v7(),
                Uuid::now_v7(),
                CreateUploadUrlRequest {
                    original_filename: "  ".to_string(),
                    declared_mime: None,
                    file_role: None,
                },
            )
            .await
            .expect_err("blank filename should fail");
        assert!(matches!(err, AppAssetError::InvalidInput(_)));
    }

    #[tokio::test]
    async fn create_upload_url_returns_conflict_when_version_already_has_upload() {
        let repo = RepoMock::default();
        repo.create_file_for_upload_error
            .lock()
            .expect("lock")
            .replace(AppAssetError::Conflict(
                "upload already exists for this asset version".to_string(),
            ));
        let svc = svc(Arc::new(repo));
        let err = svc
            .create_upload_url(
                Uuid::now_v7(),
                Uuid::now_v7(),
                Uuid::now_v7(),
                CreateUploadUrlRequest {
                    original_filename: "data.csv".to_string(),
                    declared_mime: Some("text/csv".to_string()),
                    file_role: Some("source".to_string()),
                },
            )
            .await
            .expect_err("duplicate upload should return conflict");
        assert!(matches!(
            err,
            AppAssetError::Conflict(msg) if msg == "upload already exists for this asset version"
        ));
    }

    #[test]
    fn sanitize_filename_preserves_safe_chars() {
        let result = super::sanitize_filename("my_file-v2.csv");
        assert_eq!(result, "my_file-v2.csv");
    }

    #[test]
    fn sanitize_filename_replaces_unsafe_chars() {
        let result = super::sanitize_filename("path/to../file name!.csv");
        assert!(!result.contains('/'), "path separators replaced");
        assert!(!result.contains(' '), "spaces replaced");
        assert!(!result.contains('!'), "special chars replaced");
        assert!(!result.starts_with('.'), "no accidental leading dot");
    }

    // ── complete_upload tests ─────────────────────────────────────────

    #[tokio::test]
    async fn complete_upload_with_client_provided_hashes_avoids_download() {
        let repo = Arc::new(RepoMock::default());
        let (svc, publisher) = svc_v2(repo.clone());
        let owner = Uuid::now_v7();
        let asset = Uuid::now_v7();
        let version = Uuid::now_v7();
        let file_id = Uuid::now_v7();

        let result = svc
            .complete_upload(
                owner,
                asset,
                version,
                file_id,
                CompleteUploadRequest {
                    etag: Some("etag123".to_string()),
                    sha256: Some("client-sha256".to_string()),
                    blake3: Some("client-blake3".to_string()),
                },
            )
            .await
            .expect("complete upload with client hashes");

        assert_eq!(result.sha256, Some("client-sha256".to_string()));
        assert_eq!(result.blake3, Some("client-blake3".to_string()));

        let call = repo
            .complete_file_called
            .lock()
            .expect("lock")
            .take()
            .expect("called");
        assert_eq!(call.sha256, "client-sha256");
        assert_eq!(call.blake3, "client-blake3");

        let pub_call = publisher
            .file_upload_completed_called
            .lock()
            .expect("lock")
            .expect("called");
        assert_eq!(pub_call, (asset, version, file_id));
    }

    #[tokio::test]
    async fn complete_upload_without_client_hashes_uses_streaming_hash() {
        let repo = Arc::new(RepoMock::default());
        let (svc, _publisher) = svc_v2(repo.clone());
        let owner = Uuid::now_v7();
        let asset = Uuid::now_v7();
        let version = Uuid::now_v7();
        let file_id = Uuid::now_v7();

        let result = svc
            .complete_upload(
                owner,
                asset,
                version,
                file_id,
                CompleteUploadRequest {
                    etag: None,
                    sha256: None,
                    blake3: None,
                },
            )
            .await
            .expect("complete upload without client hashes");

        // Streaming hash returns test values from StorageMock
        assert_eq!(result.sha256, Some("a1b2c3d4e5f6".to_string()));
        assert_eq!(result.blake3, Some("f6e5d4c3b2a1".to_string()));
    }

    #[tokio::test]
    async fn complete_upload_returns_not_found_for_nonexistent_file() {
        let repo = Arc::new(RepoMock::default());
        repo.get_file_by_owner_response
            .lock()
            .expect("lock")
            .replace(None);
        let (svc, _publisher) = svc_v2(repo);
        let err = svc
            .complete_upload(
                Uuid::now_v7(),
                Uuid::now_v7(),
                Uuid::now_v7(),
                Uuid::now_v7(),
                CompleteUploadRequest {
                    etag: None,
                    sha256: None,
                    blake3: None,
                },
            )
            .await
            .expect_err("nonexistent file should fail");
        assert!(matches!(err, AppAssetError::NotFound));
    }

    #[tokio::test]
    async fn complete_upload_uses_etag_from_request_over_s3_head() {
        let repo = Arc::new(RepoMock::default());
        let (svc, _publisher) = svc_v2(repo.clone());
        let owner = Uuid::now_v7();
        let asset = Uuid::now_v7();
        let version = Uuid::now_v7();
        let file_id = Uuid::now_v7();

        svc.complete_upload(
            owner,
            asset,
            version,
            file_id,
            CompleteUploadRequest {
                etag: Some("client-etag-override".to_string()),
                sha256: Some("sha".to_string()),
                blake3: Some("b3".to_string()),
            },
        )
        .await
        .expect("complete upload");

        let call = repo
            .complete_file_called
            .lock()
            .expect("lock")
            .take()
            .expect("called");
        assert_eq!(call.etag, Some("client-etag-override".to_string()));
    }

    // ── Permission isolation tests ─────────────────────────────────────

    #[tokio::test]
    async fn get_asset_returns_not_found_when_owner_mismatch() {
        let repo = Arc::new(RepoMock::default());
        repo.get_asset_by_owner_response
            .lock()
            .expect("lock")
            .replace(None);
        let svc = svc(repo);
        let seller_a = Uuid::now_v7();
        let err = svc
            .get_asset(seller_a, Uuid::now_v7())
            .await
            .expect_err("asset owned by seller B should not be visible");
        assert!(matches!(err, AppAssetError::NotFound));
    }

    #[tokio::test]
    async fn submit_review_blocks_when_list_tables_empty() {
        let repo = Arc::new(RepoMock::default());
        // Empty tables list should make submit_review fail
        repo.list_tables_response
            .lock()
            .expect("lock")
            .replace(vec![]);
        let svc = svc(repo);
        let err = svc
            .submit_review(
                Uuid::now_v7(),
                Uuid::now_v7(),
                Uuid::now_v7(),
                None,
                None,
                None,
            )
            .await
            .expect_err("no tables should fail submit_review");
        assert!(matches!(err, AppAssetError::Unprocessable(_)));
    }

    #[tokio::test]
    async fn approve_review_delegates_with_comment() {
        let repo = Arc::new(RepoMock::default());
        let svc = svc(repo.clone());
        let reviewer = Uuid::now_v7();
        let asset = Uuid::now_v7();
        let version = Uuid::now_v7();
        let out = svc
            .approve_review(
                reviewer,
                asset,
                version,
                ApproveReviewRequest {
                    comment: Some("looks good".to_string()),
                },
                None,
                None,
            )
            .await
            .expect("approve review");
        assert_eq!(out.review_status, "approved");
        assert_eq!(out.reviewer_user_id, reviewer);
        let call = repo
            .approve_review_called
            .lock()
            .expect("lock")
            .take()
            .expect("called");
        assert_eq!(
            call,
            (reviewer, asset, version, Some("looks good".to_string()))
        );
    }

    #[tokio::test]
    async fn get_quality_profile_delegates_to_repo_with_ownership() {
        let repo = Arc::new(RepoMock::default());
        let svc = svc(repo.clone());
        let owner = Uuid::now_v7();
        let asset = Uuid::now_v7();
        let version = Uuid::now_v7();
        let out = svc
            .get_quality_profile(owner, asset, version)
            .await
            .expect("get quality profile");
        assert!(out.overall_score.is_some());
        let call = repo
            .quality_profile_call
            .lock()
            .expect("lock")
            .expect("called");
        assert_eq!(call.0, owner);
        assert_eq!(call.1, asset);
        assert_eq!(call.2, version);
    }

    #[tokio::test]
    async fn create_sales_plan_rejects_negative_price() {
        let service = svc(Arc::new(RepoMock::default()));
        let err = service
            .create_sales_plan(
                Uuid::now_v7(),
                Uuid::now_v7(),
                CreateSalesPlanRequest {
                    name: "plan".to_string(),
                    description: None,
                    billing_model: BillingModel::OneTime,
                    license_scope: LicenseScope::DownloadOnce,
                    delivery_mode: DeliveryMode::Download,
                    currency: "CNY".to_string(),
                    price_amount: "-1".to_string(),
                    valid_days: None,
                    download_limit: None,
                    api_call_limit: None,
                    api_rate_limit_per_minute: None,
                    min_purchase_quantity: Some(1),
                    max_purchase_quantity: None,
                    terms: serde_json::json!({}),
                },
                None,
                None,
                None,
            )
            .await
            .expect_err("negative price should be rejected");
        assert!(matches!(err, AppAssetError::InvalidInput(_)));
    }

    #[tokio::test]
    async fn create_sales_plan_rejects_non_uppercase_currency() {
        let service = svc(Arc::new(RepoMock::default()));
        let err = service
            .create_sales_plan(
                Uuid::now_v7(),
                Uuid::now_v7(),
                CreateSalesPlanRequest {
                    name: "plan".to_string(),
                    description: None,
                    billing_model: BillingModel::OneTime,
                    license_scope: LicenseScope::DownloadOnce,
                    delivery_mode: DeliveryMode::Download,
                    currency: "cny".to_string(),
                    price_amount: "1".to_string(),
                    valid_days: None,
                    download_limit: None,
                    api_call_limit: None,
                    api_rate_limit_per_minute: None,
                    min_purchase_quantity: Some(1),
                    max_purchase_quantity: None,
                    terms: serde_json::json!({}),
                },
                None,
                None,
                None,
            )
            .await
            .expect_err("currency must be uppercase");
        assert!(matches!(err, AppAssetError::InvalidInput(_)));
    }

    #[tokio::test]
    async fn create_sales_plan_rejects_invalid_limits() {
        let service = svc(Arc::new(RepoMock::default()));
        let err = service
            .create_sales_plan(
                Uuid::now_v7(),
                Uuid::now_v7(),
                CreateSalesPlanRequest {
                    name: "plan".to_string(),
                    description: None,
                    billing_model: BillingModel::OneTime,
                    license_scope: LicenseScope::DownloadOnce,
                    delivery_mode: DeliveryMode::Download,
                    currency: "CNY".to_string(),
                    price_amount: "1".to_string(),
                    valid_days: Some(0),
                    download_limit: Some(-1),
                    api_call_limit: Some(-1),
                    api_rate_limit_per_minute: Some(-1),
                    min_purchase_quantity: Some(1),
                    max_purchase_quantity: None,
                    terms: serde_json::json!({}),
                },
                None,
                None,
                None,
            )
            .await
            .expect_err("invalid limits must fail");
        assert!(matches!(err, AppAssetError::InvalidInput(_)));
    }
}
