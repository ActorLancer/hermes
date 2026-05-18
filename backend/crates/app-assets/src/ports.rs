use async_trait::async_trait;
use serde_json::Value;
use uuid::Uuid;

use crate::{
    AdminReviewRecordSummary, AppAssetResult, AssetFileSummary, AssetSummary, AssetVersionSummary,
    ChangeRequirementItem, CreateListingRequest, CreateSalesPlanRequest, IngestionJobSummary,
    ListingEventSummary, ListingSummary, ListingVisibility, PublicAssetSummary,
    QualityProfileSummary, RestoreListingRequest, ReviewHistoryItem, ReviewRecordSummary,
    ReviewStatusSummary, SalesPlanStatus, SalesPlanSummary, TableSummary, UpdateListingRequest,
    UpdateSalesPlanRequest,
};

#[derive(Debug, Clone)]
pub struct NewAssetInput {
    pub owner_user_id: Uuid,
    pub title: String,
    pub slug: String,
    pub description: Option<String>,
    pub category: Option<String>,
    pub tags: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct NewAssetVersionInput {
    pub asset_id: Uuid,
    pub created_by: Uuid,
    pub version_label: Option<String>,
}

#[derive(Debug, Clone)]
pub struct NewAssetFileInput {
    pub file_id: Uuid,
    pub asset_id: Uuid,
    pub version_id: Uuid,
    pub owner_user_id: Uuid,
    pub original_filename: String,
    pub safe_filename: String,
    pub file_ext: Option<String>,
    pub declared_mime: Option<String>,
    pub file_role: String,
    pub minio_bucket: String,
    pub minio_object_key: String,
}

#[derive(Debug, Clone)]
pub struct CompleteAssetFileInput {
    pub file_id: Uuid,
    pub etag: Option<String>,
    pub size_bytes: i64,
    pub sha256: String,
    pub blake3: String,
    pub detected_mime: Option<String>,
    pub detected_format: Option<String>,
}

#[derive(Debug, Clone)]
pub struct StorageObjectHead {
    pub etag: Option<String>,
    pub size_bytes: i64,
    pub content_type: Option<String>,
}

#[derive(Debug, Clone)]
pub struct PresignedUpload {
    pub url: String,
    pub expires_in: u64,
    pub required_headers: Value,
}

#[derive(Debug, Clone)]
pub struct FileUploadedEventInput {
    pub file_id: Uuid,
    pub asset_id: Uuid,
    pub version_id: Uuid,
    pub owner_user_id: Uuid,
    pub minio_bucket: String,
    pub minio_object_key: String,
    pub minio_etag: Option<String>,
    pub sha256: String,
}

#[derive(Debug, Clone)]
pub struct ListListingsFilter {
    pub seller_id: Uuid,
    pub status: Option<String>,
    pub page: i64,
    pub page_size: i64,
}

#[async_trait]
#[allow(clippy::too_many_arguments)]
pub trait AssetRepository: Send + Sync {
    async fn create_asset(&self, input: NewAssetInput) -> AppAssetResult<AssetSummary>;
    async fn list_assets_by_owner(&self, owner_user_id: Uuid) -> AppAssetResult<Vec<AssetSummary>>;
    async fn get_asset_by_owner(
        &self,
        owner_user_id: Uuid,
        asset_id: Uuid,
    ) -> AppAssetResult<Option<AssetSummary>>;
    async fn get_asset_by_slug_public(
        &self,
        slug: &str,
    ) -> AppAssetResult<Option<PublicAssetSummary>>;
    async fn update_asset(
        &self,
        owner_user_id: Uuid,
        asset_id: Uuid,
        title: Option<String>,
        description: Option<String>,
        category: Option<String>,
        tags: Option<Vec<String>>,
    ) -> AppAssetResult<Option<AssetSummary>>;

    async fn create_version(
        &self,
        input: NewAssetVersionInput,
    ) -> AppAssetResult<AssetVersionSummary>;
    async fn list_versions(
        &self,
        owner_user_id: Uuid,
        asset_id: Uuid,
    ) -> AppAssetResult<Vec<AssetVersionSummary>>;
    async fn get_version(
        &self,
        owner_user_id: Uuid,
        asset_id: Uuid,
        version_id: Uuid,
    ) -> AppAssetResult<Option<AssetVersionSummary>>;

    async fn create_file_for_upload(
        &self,
        input: NewAssetFileInput,
    ) -> AppAssetResult<AssetFileSummary>;
    async fn get_file_by_owner(
        &self,
        owner_user_id: Uuid,
        asset_id: Uuid,
        version_id: Uuid,
        file_id: Uuid,
    ) -> AppAssetResult<Option<AssetFileSummary>>;
    async fn complete_file(
        &self,
        owner_user_id: Uuid,
        input: CompleteAssetFileInput,
    ) -> AppAssetResult<Option<AssetFileSummary>>;
    async fn list_files(
        &self,
        owner_user_id: Uuid,
        asset_id: Uuid,
        version_id: Uuid,
    ) -> AppAssetResult<Vec<AssetFileSummary>>;

    async fn list_ingestion_jobs(
        &self,
        owner_user_id: Uuid,
        asset_id: Uuid,
        version_id: Uuid,
    ) -> AppAssetResult<Vec<IngestionJobSummary>>;
    async fn list_tables(
        &self,
        owner_user_id: Uuid,
        asset_id: Uuid,
        version_id: Uuid,
    ) -> AppAssetResult<Vec<TableSummary>>;
    async fn get_table(
        &self,
        owner_user_id: Uuid,
        asset_id: Uuid,
        version_id: Uuid,
        table_id: Uuid,
    ) -> AppAssetResult<Option<TableSummary>>;
    async fn get_quality_profile(
        &self,
        owner_user_id: Uuid,
        asset_id: Uuid,
        version_id: Uuid,
    ) -> AppAssetResult<Option<QualityProfileSummary>>;

    async fn submit_review(
        &self,
        owner_user_id: Uuid,
        asset_id: Uuid,
        version_id: Uuid,
        idempotency_key: Option<String>,
        request_id: Option<String>,
        correlation_id: Option<String>,
    ) -> AppAssetResult<ReviewRecordSummary>;
    async fn list_review_queue(&self) -> AppAssetResult<Vec<ReviewRecordSummary>>;
    async fn get_review_record(
        &self,
        asset_id: Uuid,
        version_id: Uuid,
    ) -> AppAssetResult<Option<ReviewRecordSummary>>;
    async fn get_review_record_by_request_id(
        &self,
        review_request_id: Uuid,
    ) -> AppAssetResult<Option<ReviewRecordSummary>>;
    async fn get_review_record_admin(
        &self,
        asset_id: Uuid,
        version_id: Uuid,
    ) -> AppAssetResult<Option<AdminReviewRecordSummary>> {
        let _ = (asset_id, version_id);
        Ok(None)
    }
    async fn get_review_record_admin_by_request_id(
        &self,
        review_request_id: Uuid,
    ) -> AppAssetResult<Option<AdminReviewRecordSummary>> {
        let _ = review_request_id;
        Ok(None)
    }
    async fn start_review(
        &self,
        reviewer_user_id: Uuid,
        asset_id: Uuid,
        version_id: Uuid,
        request_id: Option<String>,
        correlation_id: Option<String>,
    ) -> AppAssetResult<Option<ReviewRecordSummary>>;
    async fn approve_review(
        &self,
        reviewer_user_id: Uuid,
        asset_id: Uuid,
        version_id: Uuid,
        comment: Option<String>,
        request_id: Option<String>,
        correlation_id: Option<String>,
    ) -> AppAssetResult<Option<ReviewRecordSummary>>;
    async fn reject_review(
        &self,
        reviewer_user_id: Uuid,
        asset_id: Uuid,
        version_id: Uuid,
        comment: Option<String>,
        rejection_reason: String,
        request_id: Option<String>,
        correlation_id: Option<String>,
    ) -> AppAssetResult<Option<ReviewRecordSummary>>;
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
    ) -> AppAssetResult<Option<ReviewRecordSummary>>;
    async fn suspend_asset(
        &self,
        reviewer_user_id: Uuid,
        asset_id: Uuid,
        request_id: Option<String>,
        correlation_id: Option<String>,
    ) -> AppAssetResult<Option<AssetSummary>>;
    async fn get_review_status(
        &self,
        owner_user_id: Uuid,
        asset_id: Uuid,
    ) -> AppAssetResult<Option<ReviewStatusSummary>>;
    async fn list_review_history(
        &self,
        owner_user_id: Uuid,
        asset_id: Uuid,
    ) -> AppAssetResult<Vec<ReviewHistoryItem>>;
    async fn cancel_review(
        &self,
        owner_user_id: Uuid,
        asset_id: Uuid,
        request_id: Option<String>,
        correlation_id: Option<String>,
    ) -> AppAssetResult<Option<ReviewRecordSummary>>;

    async fn list_public_assets(&self) -> AppAssetResult<Vec<PublicAssetSummary>>;
    async fn get_public_quality_summary(
        &self,
        slug: &str,
    ) -> AppAssetResult<Option<QualityProfileSummary>>;
    async fn get_public_schema_summary(
        &self,
        slug: &str,
    ) -> AppAssetResult<Option<Vec<TableSummary>>>;

    async fn create_listing(
        &self,
        seller_user_id: Uuid,
        req: CreateListingRequest,
        idempotency_key: Option<String>,
        request_id: Option<String>,
        correlation_id: Option<String>,
    ) -> AppAssetResult<ListingSummary> {
        let _ = (
            seller_user_id,
            req,
            idempotency_key,
            request_id,
            correlation_id,
        );
        Err(crate::AppAssetError::ServiceUnavailable(
            "listing create not implemented".to_string(),
        ))
    }

    async fn update_listing(
        &self,
        seller_user_id: Uuid,
        listing_id: Uuid,
        req: UpdateListingRequest,
        request_id: Option<String>,
        correlation_id: Option<String>,
    ) -> AppAssetResult<Option<ListingSummary>> {
        let _ = (seller_user_id, listing_id, req, request_id, correlation_id);
        Ok(None)
    }

    async fn get_listing_for_seller(
        &self,
        seller_user_id: Uuid,
        listing_id: Uuid,
    ) -> AppAssetResult<Option<ListingSummary>> {
        let _ = (seller_user_id, listing_id);
        Ok(None)
    }

    async fn list_listings_for_seller(
        &self,
        filter: ListListingsFilter,
    ) -> AppAssetResult<Vec<ListingSummary>> {
        let _ = filter;
        Ok(vec![])
    }

    async fn list_all_admin_listings(
        &self,
        status: Option<String>,
        page: i64,
        page_size: i64,
    ) -> AppAssetResult<Vec<ListingSummary>> {
        let _ = (status, page, page_size);
        Ok(vec![])
    }

    async fn get_listing_admin(&self, listing_id: Uuid) -> AppAssetResult<Option<ListingSummary>> {
        let _ = listing_id;
        Ok(None)
    }

    async fn list_listing_events_admin(
        &self,
        listing_id: Uuid,
    ) -> AppAssetResult<Vec<ListingEventSummary>> {
        let _ = listing_id;
        Ok(vec![])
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
        let _ = (
            seller_user_id,
            listing_id,
            visibility,
            reason,
            request_id,
            correlation_id,
        );
        Ok(None)
    }

    async fn pause_listing(
        &self,
        seller_user_id: Uuid,
        listing_id: Uuid,
        reason: Option<String>,
        request_id: Option<String>,
        correlation_id: Option<String>,
    ) -> AppAssetResult<Option<ListingSummary>> {
        let _ = (
            seller_user_id,
            listing_id,
            reason,
            request_id,
            correlation_id,
        );
        Ok(None)
    }

    async fn archive_listing(
        &self,
        seller_user_id: Uuid,
        listing_id: Uuid,
        reason: Option<String>,
        request_id: Option<String>,
        correlation_id: Option<String>,
    ) -> AppAssetResult<Option<ListingSummary>> {
        let _ = (
            seller_user_id,
            listing_id,
            reason,
            request_id,
            correlation_id,
        );
        Ok(None)
    }

    async fn force_unlist_listing(
        &self,
        admin_user_id: Uuid,
        listing_id: Uuid,
        reason: String,
        request_id: Option<String>,
        correlation_id: Option<String>,
    ) -> AppAssetResult<Option<ListingSummary>> {
        let _ = (
            admin_user_id,
            listing_id,
            reason,
            request_id,
            correlation_id,
        );
        Ok(None)
    }

    async fn restore_listing(
        &self,
        admin_user_id: Uuid,
        listing_id: Uuid,
        req: RestoreListingRequest,
        request_id: Option<String>,
        correlation_id: Option<String>,
    ) -> AppAssetResult<Option<ListingSummary>> {
        let _ = (admin_user_id, listing_id, req, request_id, correlation_id);
        Ok(None)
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
        let _ = (
            seller_user_id,
            listing_id,
            req,
            idempotency_key,
            request_id,
            correlation_id,
        );
        Err(crate::AppAssetError::ServiceUnavailable(
            "sales plan create not implemented".to_string(),
        ))
    }

    async fn list_sales_plans_for_listing_seller(
        &self,
        seller_user_id: Uuid,
        listing_id: Uuid,
    ) -> AppAssetResult<Vec<SalesPlanSummary>> {
        let _ = (seller_user_id, listing_id);
        Ok(vec![])
    }

    async fn update_sales_plan(
        &self,
        seller_user_id: Uuid,
        sales_plan_id: Uuid,
        req: UpdateSalesPlanRequest,
        request_id: Option<String>,
        correlation_id: Option<String>,
    ) -> AppAssetResult<Option<SalesPlanSummary>> {
        let _ = (
            seller_user_id,
            sales_plan_id,
            req,
            request_id,
            correlation_id,
        );
        Ok(None)
    }

    async fn change_sales_plan_status(
        &self,
        seller_user_id: Uuid,
        sales_plan_id: Uuid,
        to_status: SalesPlanStatus,
        request_id: Option<String>,
        correlation_id: Option<String>,
    ) -> AppAssetResult<Option<SalesPlanSummary>> {
        let _ = (
            seller_user_id,
            sales_plan_id,
            to_status,
            request_id,
            correlation_id,
        );
        Ok(None)
    }

    async fn get_public_listing_by_id(
        &self,
        listing_id: Uuid,
    ) -> AppAssetResult<Option<ListingSummary>> {
        let _ = listing_id;
        Ok(None)
    }

    async fn list_public_listing_sales_plans(
        &self,
        listing_id: Uuid,
    ) -> AppAssetResult<Vec<SalesPlanSummary>> {
        let _ = listing_id;
        Ok(vec![])
    }

    async fn get_public_sales_plan_by_id(
        &self,
        sales_plan_id: Uuid,
    ) -> AppAssetResult<Option<SalesPlanSummary>> {
        let _ = sales_plan_id;
        Ok(None)
    }
}

#[async_trait]
pub trait ObjectStorage: Send + Sync {
    async fn create_presigned_put(
        &self,
        bucket: &str,
        key: &str,
        content_type: Option<&str>,
        expires_in_secs: u64,
    ) -> AppAssetResult<PresignedUpload>;
    async fn head_object(&self, bucket: &str, key: &str) -> AppAssetResult<StorageObjectHead>;
    async fn get_object(&self, bucket: &str, key: &str) -> AppAssetResult<Vec<u8>>;
    async fn get_object_hashed(
        &self,
        bucket: &str,
        key: &str,
    ) -> AppAssetResult<(Vec<u8>, String, String)>;
    async fn put_object(
        &self,
        bucket: &str,
        key: &str,
        bytes: Vec<u8>,
        content_type: Option<&str>,
    ) -> AppAssetResult<()> {
        let _ = (bucket, key, bytes, content_type);
        Err(crate::AppAssetError::ServiceUnavailable(
            "object storage put_object not implemented".to_string(),
        ))
    }
}

#[async_trait]
pub trait AssetEventPublisher: Send + Sync {
    async fn publish_file_uploaded(&self, input: FileUploadedEventInput) -> AppAssetResult<()>;

    async fn publish_file_upload_completed(
        &self,
        asset_id: Uuid,
        version_id: Uuid,
        file_id: Uuid,
    ) -> AppAssetResult<()>;

    async fn publish_ingestion_started(
        &self,
        asset_id: Uuid,
        version_id: Uuid,
        file_id: Uuid,
    ) -> AppAssetResult<()>;

    async fn publish_ingestion_failed(
        &self,
        asset_id: Uuid,
        version_id: Uuid,
        file_id: Uuid,
        error_code: &str,
        error_message: &str,
    ) -> AppAssetResult<()>;

    async fn publish_file_standardized(
        &self,
        asset_id: Uuid,
        version_id: Uuid,
        table_id: Uuid,
        schema_fingerprint: &str,
    ) -> AppAssetResult<()>;

    async fn publish_iceberg_table_registered(
        &self,
        asset_id: Uuid,
        version_id: Uuid,
        table_id: Uuid,
    ) -> AppAssetResult<()>;

    async fn publish_review_submitted(
        &self,
        asset_id: Uuid,
        version_id: Uuid,
        owner_user_id: Uuid,
    ) -> AppAssetResult<()>;
    async fn publish_review_approved(
        &self,
        asset_id: Uuid,
        version_id: Uuid,
        reviewer_user_id: Uuid,
    ) -> AppAssetResult<()>;
    async fn publish_review_rejected(
        &self,
        asset_id: Uuid,
        version_id: Uuid,
        reviewer_user_id: Uuid,
    ) -> AppAssetResult<()>;
}
