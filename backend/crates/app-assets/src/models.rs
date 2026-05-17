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

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ListingStatus {
    Draft,
    Active,
    Paused,
    Archived,
    ForceUnlisted,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ListingVisibility {
    Private,
    Unlisted,
    Public,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SalesPlanStatus {
    Draft,
    Active,
    Paused,
    Archived,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum BillingModel {
    OneTime,
    Subscription,
    UsageBased,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum LicenseScope {
    DownloadOnce,
    TimeLimited,
    ApiSubscription,
    UsageBased,
    Hybrid,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum DeliveryMode {
    Download,
    Api,
    DownloadAndApi,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct CreateListingRequest {
    pub asset_id: Uuid,
    pub asset_version_id: Uuid,
    pub title: String,
    pub slug: String,
    pub summary: String,
    pub description: Option<String>,
    pub visibility: ListingVisibility,
    pub category_id: Option<Uuid>,
    #[serde(default)]
    pub tags: Vec<String>,
    pub cover_object_key: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct UpdateListingRequest {
    pub title: Option<String>,
    pub summary: Option<String>,
    pub description: Option<String>,
    pub visibility: Option<ListingVisibility>,
    pub category_id: Option<Uuid>,
    pub tags: Option<Vec<String>>,
    pub cover_object_key: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ListingSummary {
    pub id: Uuid,
    pub seller_id: Uuid,
    pub asset_id: Uuid,
    pub asset_version_id: Uuid,
    pub title: String,
    pub slug: String,
    pub summary: String,
    pub description: Option<String>,
    pub visibility: ListingVisibility,
    pub status: ListingStatus,
    pub category_id: Option<Uuid>,
    pub tags: Vec<String>,
    pub content_hash: String,
    pub metadata_hash: Option<String>,
    pub quality_report_hash: Option<String>,
    pub published_at: Option<OffsetDateTime>,
    pub paused_at: Option<OffsetDateTime>,
    pub archived_at: Option<OffsetDateTime>,
    pub force_unlisted_at: Option<OffsetDateTime>,
    pub force_unlisted_by: Option<Uuid>,
    pub force_unlisted_reason: Option<String>,
    pub created_at: OffsetDateTime,
    pub updated_at: OffsetDateTime,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ListingEventSummary {
    pub id: Uuid,
    pub listing_id: Uuid,
    pub sales_plan_id: Option<Uuid>,
    pub actor_id: Uuid,
    pub actor_role: String,
    pub action: String,
    pub from_status: Option<String>,
    pub to_status: Option<String>,
    pub comment: Option<String>,
    pub metadata: Value,
    pub created_at: OffsetDateTime,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ChangeListingStatusRequest {
    pub reason: Option<String>,
    pub visibility: Option<ListingVisibility>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ForceUnlistRequest {
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct RestoreListingRequest {
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct CreateSalesPlanRequest {
    pub name: String,
    pub description: Option<String>,
    pub billing_model: BillingModel,
    pub license_scope: LicenseScope,
    pub delivery_mode: DeliveryMode,
    pub currency: String,
    pub price_amount: String,
    pub valid_days: Option<i32>,
    pub download_limit: Option<i32>,
    pub api_call_limit: Option<i64>,
    pub api_rate_limit_per_minute: Option<i32>,
    pub min_purchase_quantity: Option<i32>,
    pub max_purchase_quantity: Option<i32>,
    #[serde(default)]
    pub terms: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct UpdateSalesPlanRequest {
    pub name: Option<String>,
    pub description: Option<String>,
    pub billing_model: Option<BillingModel>,
    pub license_scope: Option<LicenseScope>,
    pub delivery_mode: Option<DeliveryMode>,
    pub currency: Option<String>,
    pub price_amount: Option<String>,
    pub valid_days: Option<i32>,
    pub download_limit: Option<i32>,
    pub api_call_limit: Option<i64>,
    pub api_rate_limit_per_minute: Option<i32>,
    pub min_purchase_quantity: Option<i32>,
    pub max_purchase_quantity: Option<i32>,
    pub terms: Option<Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct SalesPlanSummary {
    pub id: Uuid,
    pub listing_id: Uuid,
    pub seller_id: Uuid,
    pub asset_id: Uuid,
    pub asset_version_id: Uuid,
    pub name: String,
    pub description: Option<String>,
    pub status: SalesPlanStatus,
    pub billing_model: BillingModel,
    pub license_scope: LicenseScope,
    pub delivery_mode: DeliveryMode,
    pub currency: String,
    pub price_amount: f64,
    pub valid_days: Option<i32>,
    pub download_limit: Option<i32>,
    pub api_call_limit: Option<i64>,
    pub api_rate_limit_per_minute: Option<i32>,
    pub min_purchase_quantity: i32,
    pub max_purchase_quantity: Option<i32>,
    pub terms: Value,
    pub active_version_no: i32,
    pub active_version_id: Option<Uuid>,
    pub activated_at: Option<OffsetDateTime>,
    pub paused_at: Option<OffsetDateTime>,
    pub archived_at: Option<OffsetDateTime>,
    pub created_at: OffsetDateTime,
    pub updated_at: OffsetDateTime,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct SalesPlanVersionSummary {
    pub id: Uuid,
    pub sales_plan_id: Uuid,
    pub version_no: i32,
    pub listing_id: Uuid,
    pub asset_id: Uuid,
    pub asset_version_id: Uuid,
    pub name: String,
    pub description: Option<String>,
    pub billing_model: BillingModel,
    pub license_scope: LicenseScope,
    pub delivery_mode: DeliveryMode,
    pub currency: String,
    pub price_amount: f64,
    pub valid_days: Option<i32>,
    pub download_limit: Option<i32>,
    pub api_call_limit: Option<i64>,
    pub api_rate_limit_per_minute: Option<i32>,
    pub terms: Value,
    pub snapshot_hash: String,
    pub created_by: Uuid,
    pub created_at: OffsetDateTime,
}
