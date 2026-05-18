use serde::{Deserialize, Serialize};
use serde_json::Value;
use time::OffsetDateTime;
use utoipa::ToSchema;
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct CreateAssetRequest {
    pub title: String,
    pub slug: String,
    pub description: Option<String>,
    pub category: Option<String>,
    #[serde(default)]
    pub tags: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct UpdateAssetRequest {
    pub title: Option<String>,
    pub description: Option<String>,
    pub category: Option<String>,
    pub tags: Option<Vec<String>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct CreateAssetVersionRequest {
    pub version_label: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct CreateUploadUrlRequest {
    pub original_filename: String,
    pub declared_mime: Option<String>,
    pub file_role: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct CompleteUploadRequest {
    pub etag: Option<String>,
    pub sha256: Option<String>,
    pub blake3: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct RejectReviewRequest {
    pub review_comment: Option<String>,
    pub rejection_reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ApproveReviewRequest {
    pub comment: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct RequestChangesReviewRequest {
    pub review_comment: Option<String>,
    pub reason: Option<String>,
    #[serde(default)]
    pub requirements: Vec<ChangeRequirementItem>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ChangeRequirementItem {
    pub field: String,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct AssetSummary {
    pub id: Uuid,
    pub owner_user_id: Uuid,
    pub title: String,
    pub slug: String,
    pub description: Option<String>,
    pub category: Option<String>,
    pub tags: Vec<String>,
    pub visibility: String,
    pub status: String,
    pub current_version_id: Option<Uuid>,
    pub created_at: OffsetDateTime,
    pub updated_at: OffsetDateTime,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct AssetVersionSummary {
    pub id: Uuid,
    pub asset_id: Uuid,
    pub version_no: i32,
    pub version_label: Option<String>,
    pub status: String,
    pub schema_fingerprint: Option<String>,
    pub content_fingerprint: Option<String>,
    pub raw_total_bytes: i64,
    pub parquet_total_bytes: i64,
    pub row_count: Option<i64>,
    pub table_count: Option<i32>,
    pub created_by: Uuid,
    pub created_at: OffsetDateTime,
    pub updated_at: OffsetDateTime,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct AssetFileSummary {
    pub id: Uuid,
    pub asset_id: Uuid,
    pub version_id: Uuid,
    pub owner_user_id: Uuid,
    pub original_filename: String,
    pub safe_filename: String,
    pub file_ext: Option<String>,
    pub declared_mime: Option<String>,
    pub detected_mime: Option<String>,
    pub detected_format: Option<String>,
    pub file_role: String,
    pub size_bytes: Option<i64>,
    pub sha256: Option<String>,
    pub blake3: Option<String>,
    pub minio_bucket: String,
    pub minio_object_key: String,
    pub minio_etag: Option<String>,
    pub upload_status: String,
    pub ingestion_status: String,
    pub created_at: OffsetDateTime,
    pub uploaded_at: Option<OffsetDateTime>,
    pub completed_at: Option<OffsetDateTime>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct UploadUrlResponse {
    pub file_id: Uuid,
    pub upload_url: String,
    pub bucket: String,
    pub object_key: String,
    pub expires_in: u64,
    pub required_headers: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct TableSummary {
    pub id: Uuid,
    pub table_name: String,
    pub display_name: Option<String>,
    pub row_count: Option<i64>,
    pub column_count: Option<i32>,
    pub schema_json: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct QualityProfileSummary {
    pub id: Uuid,
    pub table_id: Uuid,
    pub row_count: Option<i64>,
    pub column_count: Option<i32>,
    pub file_count: Option<i32>,
    pub parquet_size_bytes: Option<i64>,
    pub raw_size_bytes: Option<i64>,
    pub completeness_score: Option<f64>,
    pub uniqueness_score: Option<f64>,
    pub validity_score: Option<f64>,
    pub consistency_score: Option<f64>,
    pub overall_score: Option<f64>,
    pub profile_json: Value,
    pub generated_at: OffsetDateTime,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct IngestionJobSummary {
    pub id: Uuid,
    pub asset_id: Uuid,
    pub version_id: Uuid,
    pub source_file_id: Uuid,
    pub job_type: String,
    pub status: String,
    pub attempt_count: i32,
    pub idempotency_key: String,
    pub input_format: Option<String>,
    pub output_summary: Value,
    pub error_code: Option<String>,
    pub error_message: Option<String>,
    pub started_at: Option<OffsetDateTime>,
    pub finished_at: Option<OffsetDateTime>,
    pub created_at: OffsetDateTime,
    pub updated_at: OffsetDateTime,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ReviewRecordSummary {
    pub id: Uuid,
    pub asset_id: Uuid,
    pub version_id: Uuid,
    pub reviewer_user_id: Uuid,
    pub review_status: String,
    pub review_comment: Option<String>,
    pub rejection_reason: Option<String>,
    pub submitted_at: Option<OffsetDateTime>,
    pub reviewed_at: Option<OffsetDateTime>,
    pub created_at: OffsetDateTime,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct AdminReviewRecordSummary {
    pub id: Uuid,
    pub asset_id: Uuid,
    pub version_id: Uuid,
    pub reviewer_user_id: Uuid,
    pub review_status: String,
    pub review_comment: Option<String>,
    pub rejection_reason: Option<String>,
    pub submitted_at: Option<OffsetDateTime>,
    pub reviewed_at: Option<OffsetDateTime>,
    pub created_at: OffsetDateTime,
    pub review_round: i32,
    pub review_version: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ReviewStatusCurrent {
    pub review_request_id: Uuid,
    pub status: String,
    pub review_round: i32,
    pub submitted_at: OffsetDateTime,
    pub reviewer_id: Option<Uuid>,
    pub decided_at: Option<OffsetDateTime>,
    pub decision_reason: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ReviewStatusSummary {
    pub asset_id: Uuid,
    pub asset_status: String,
    pub review_status: Option<String>,
    pub review_version: i64,
    pub current_review: Option<ReviewStatusCurrent>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ReviewHistoryItem {
    pub review_request_id: Uuid,
    pub review_round: i32,
    pub status: String,
    pub submitted_at: OffsetDateTime,
    pub decided_at: Option<OffsetDateTime>,
    pub decision_reason: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ReviewHistoryResponse {
    pub asset_id: Uuid,
    pub items: Vec<ReviewHistoryItem>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct PublicAssetSummary {
    pub id: Uuid,
    pub slug: String,
    pub title: String,
    pub description: Option<String>,
    pub category: Option<String>,
    pub tags: Vec<String>,
    pub version_no: Option<i32>,
    pub approved_at: Option<OffsetDateTime>,
    pub quality_overall_score: Option<f64>,
}

pub use domain_marketplace::{
    BillingModel, ChangeListingStatusRequest, CreateListingRequest, CreateSalesPlanRequest,
    DeliveryMode, ForceUnlistRequest, LicenseScope, ListingEventSummary, ListingStatus,
    ListingSummary, ListingVisibility, RestoreListingRequest, SalesPlanStatus, SalesPlanSummary,
    SalesPlanVersionSummary, UpdateListingRequest, UpdateSalesPlanRequest,
};
