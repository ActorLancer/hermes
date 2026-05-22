use serde::{Deserialize, Serialize};
use serde_json::Value;
use time::OffsetDateTime;
use utoipa::ToSchema;
use uuid::Uuid;

mod catalog;

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema, PartialEq, Eq, sqlx::Type)]
#[serde(rename_all = "snake_case")]
#[sqlx(type_name = "listing_status", rename_all = "snake_case")]
pub enum ListingStatus {
    Draft,
    Active,
    Paused,
    Archived,
    ForceUnlisted,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema, PartialEq, Eq, sqlx::Type)]
#[serde(rename_all = "snake_case")]
#[sqlx(type_name = "listing_visibility", rename_all = "snake_case")]
pub enum ListingVisibility {
    Private,
    Unlisted,
    Public,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema, PartialEq, Eq, sqlx::Type)]
#[serde(rename_all = "snake_case")]
#[sqlx(type_name = "sales_plan_status", rename_all = "snake_case")]
pub enum SalesPlanStatus {
    Draft,
    Active,
    Paused,
    Archived,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema, PartialEq, Eq, sqlx::Type)]
#[serde(rename_all = "snake_case")]
#[sqlx(type_name = "billing_model", rename_all = "snake_case")]
pub enum BillingModel {
    OneTime,
    Subscription,
    UsageBased,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema, PartialEq, Eq, sqlx::Type)]
#[serde(rename_all = "snake_case")]
#[sqlx(type_name = "license_scope", rename_all = "snake_case")]
pub enum LicenseScope {
    DownloadOnce,
    TimeLimited,
    ApiSubscription,
    UsageBased,
    Hybrid,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema, PartialEq, Eq, sqlx::Type)]
#[serde(rename_all = "snake_case")]
#[sqlx(type_name = "delivery_mode", rename_all = "snake_case")]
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
    pub price_amount: String,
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
    pub price_amount: String,
    pub valid_days: Option<i32>,
    pub download_limit: Option<i32>,
    pub api_call_limit: Option<i64>,
    pub api_rate_limit_per_minute: Option<i32>,
    pub terms: Value,
    pub snapshot_hash: String,
    pub created_by: Uuid,
    pub created_at: OffsetDateTime,
}

pub use catalog::*;
