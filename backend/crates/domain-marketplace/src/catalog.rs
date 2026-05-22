use serde::{Deserialize, Serialize};
use serde_json::Value;
use time::OffsetDateTime;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::SalesPlanSummary;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum CatalogProductStatus {
    Draft,
    Indexing,
    Published,
    Hidden,
    Suspended,
    Archived,
}

impl CatalogProductStatus {
    pub fn is_public(self) -> bool {
        matches!(self, Self::Published)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum CatalogIndexJobStatus {
    Pending,
    Locked,
    Completed,
    Failed,
    Dead,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum CatalogIndexJobType {
    UpsertProduct,
    RefreshSearchDocument,
    RefreshSnapshot,
    UnpublishProduct,
    DeleteProduct,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum CatalogCurationStatus {
    Active,
    Hidden,
    Expired,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum CatalogTagStatus {
    Active,
    Hidden,
    Archived,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum CatalogTagType {
    Domain,
    Scenario,
    Format,
    Quality,
    Delivery,
    Chain,
    Custom,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema, Default)]
#[serde(rename_all = "snake_case")]
pub enum CatalogSearchSort {
    #[default]
    Relevance,
    PublishedDesc,
    PriceAsc,
    PriceDesc,
    QualityDesc,
    TrustDesc,
    PopularityDesc,
    SalesDesc,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct CatalogCategorySummary {
    pub id: Uuid,
    pub code: String,
    pub name: String,
    pub description: Option<String>,
    pub parent_id: Option<Uuid>,
    pub sort_order: i32,
    pub is_active: bool,
    #[schema(no_recursion)]
    pub children: Vec<CatalogCategorySummary>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct CatalogTagSummary {
    pub id: Uuid,
    pub slug: String,
    pub name: String,
    pub tag_type: CatalogTagType,
    pub usage_count: i32,
    pub status: CatalogTagStatus,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct CatalogSellerPublicProfile {
    pub id: Uuid,
    pub seller_id: Uuid,
    pub public_slug: String,
    pub display_name: String,
    pub avatar_url: Option<String>,
    pub bio: Option<String>,
    pub data_domains: Vec<String>,
    pub published_product_count: i32,
    pub total_sales_count: i64,
    pub average_quality_score: Option<f64>,
    pub chain_verified_product_count: i32,
    pub trust_summary: Value,
    pub status: String,
    pub created_at: OffsetDateTime,
    pub updated_at: OffsetDateTime,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct CatalogMarketplaceMetrics {
    pub product_id: Uuid,
    pub view_count: i64,
    pub click_count: i64,
    pub favorite_count: i64,
    pub order_count: i64,
    pub paid_order_count: i64,
    pub download_delivery_count: i64,
    pub api_call_count: i64,
    pub last_viewed_at: Option<OffsetDateTime>,
    pub last_ordered_at: Option<OffsetDateTime>,
    pub popularity_score: f64,
    pub conversion_score: f64,
    pub trust_score: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct CatalogProductCard {
    pub id: Uuid,
    pub listing_id: Uuid,
    pub public_slug: String,
    pub title: String,
    pub subtitle: Option<String>,
    pub summary: String,
    pub description: Option<String>,
    pub seller_id: Uuid,
    pub seller_public_slug: Option<String>,
    pub seller_display_name: Option<String>,
    pub asset_id: Uuid,
    pub asset_version_id: Option<Uuid>,
    pub category_ids: Vec<Uuid>,
    pub tag_slugs: Vec<String>,
    pub delivery_modes: Vec<String>,
    pub data_domain: Option<String>,
    pub data_region: Option<String>,
    pub data_update_frequency: Option<String>,
    pub quality_score: Option<f64>,
    pub quality_grade: Option<String>,
    pub chain_verified: bool,
    pub sample_available: bool,
    pub preview_available: bool,
    pub min_price_cents: Option<i64>,
    pub max_price_cents: Option<i64>,
    pub currency: String,
    pub sales_plan_count: i32,
    pub popularity_score: f64,
    pub sales_score: f64,
    pub trust_score: f64,
    pub published_at: Option<OffsetDateTime>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct CatalogProductDetail {
    pub product: CatalogProductCard,
    pub description: Option<String>,
    pub quality_summary: Value,
    pub chain_proof_summary: Value,
    pub preview: CatalogPreviewSummary,
    pub seller_profile: Option<CatalogSellerPublicProfile>,
    pub sales_plans: Vec<SalesPlanSummary>,
    pub metrics: Option<CatalogMarketplaceMetrics>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct CatalogPreviewSummary {
    pub sample_available: bool,
    pub preview_available: bool,
    pub fields: Vec<CatalogPreviewField>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct CatalogPreviewField {
    pub table_name: Option<String>,
    pub name: String,
    #[serde(rename = "type")]
    pub field_type: String,
    pub description: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct CatalogFacetBucket {
    pub key: String,
    pub label: String,
    pub count: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct CatalogFacets {
    pub categories: Vec<CatalogFacetBucket>,
    pub tags: Vec<CatalogFacetBucket>,
    pub sellers: Vec<CatalogFacetBucket>,
    pub delivery_modes: Vec<CatalogFacetBucket>,
    pub price_ranges: Vec<CatalogFacetBucket>,
    pub quality_ranges: Vec<CatalogFacetBucket>,
    pub chain_verified: Vec<CatalogFacetBucket>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct CatalogSearchResponse {
    pub items: Vec<CatalogProductCard>,
    pub facets: CatalogFacets,
    pub total: i64,
    pub page: i64,
    pub page_size: i64,
    pub sort: CatalogSearchSort,
    pub query: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct CatalogPurchaseIntentRequest {
    pub sales_plan_id: Uuid,
    pub quantity: Option<i32>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct CatalogPurchaseIntentResponse {
    pub can_purchase: bool,
    pub product_id: Uuid,
    pub listing_id: Uuid,
    pub sales_plan_id: Uuid,
    pub price_snapshot: CatalogPurchasePriceSnapshot,
    pub next: CatalogPurchaseIntentNext,
    pub quantity: i32,
    pub subtotal_amount: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct CatalogPurchasePriceSnapshot {
    pub price_cents: i64,
    pub price_amount: String,
    pub currency: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct CatalogPurchaseIntentNext {
    pub create_order_endpoint: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct CatalogIndexJobSummary {
    pub id: Uuid,
    pub product_id: Option<Uuid>,
    pub source_type: String,
    pub source_id: Uuid,
    pub job_type: String,
    pub status: String,
    pub priority: i32,
    pub idempotency_key: String,
    pub scheduled_at: OffsetDateTime,
    pub locked_by: Option<String>,
    pub locked_until: Option<OffsetDateTime>,
    pub attempts: i32,
    pub max_attempts: i32,
    pub last_error: Option<String>,
    pub created_at: OffsetDateTime,
    pub updated_at: OffsetDateTime,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct CatalogCurationSummary {
    pub id: Uuid,
    pub curation_key: String,
    pub title: String,
    pub description: Option<String>,
    pub product_id: Uuid,
    pub sort_order: i32,
    pub status: CatalogCurationStatus,
    pub starts_at: Option<OffsetDateTime>,
    pub ends_at: Option<OffsetDateTime>,
    pub created_by: Uuid,
    pub created_at: OffsetDateTime,
    pub updated_at: OffsetDateTime,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct CatalogPublicProfileUpsertRequest {
    pub public_slug: String,
    pub display_name: String,
    pub avatar_url: Option<String>,
    pub bio: Option<String>,
    #[serde(default)]
    pub data_domains: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct CatalogHideProductRequest {
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct CatalogRestoreProductRequest {
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct CatalogFavoriteSummary {
    pub product: CatalogProductCard,
    pub favorited_at: OffsetDateTime,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct CatalogRecentlyViewedSummary {
    pub product: CatalogProductCard,
    pub viewed_at: OffsetDateTime,
}

pub fn normalize_catalog_slug(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut last_dash = false;
    for ch in input.chars() {
        let mapped = match ch {
            'A'..='Z' => ch.to_ascii_lowercase(),
            'a'..='z' | '0'..='9' => ch,
            _ => '-',
        };
        if mapped == '-' {
            if !last_dash && !out.is_empty() {
                out.push('-');
            }
            last_dash = true;
        } else {
            out.push(mapped);
            last_dash = false;
        }
    }
    out.trim_matches('-').to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_product_status_is_public_only_for_published() {
        assert!(CatalogProductStatus::Published.is_public());
        assert!(!CatalogProductStatus::Draft.is_public());
        assert!(!CatalogProductStatus::Indexing.is_public());
        assert!(!CatalogProductStatus::Hidden.is_public());
        assert!(!CatalogProductStatus::Suspended.is_public());
        assert!(!CatalogProductStatus::Archived.is_public());
    }

    #[test]
    fn normalize_catalog_slug_handles_case_whitespace_and_symbols() {
        let slug = normalize_catalog_slug("  GDP Data @ 2026 / CN  ");
        assert_eq!(slug, "gdp-data-2026-cn");
    }

    #[test]
    fn normalize_catalog_slug_collapses_consecutive_separators() {
        let slug = normalize_catalog_slug("A___B---C***D");
        assert_eq!(slug, "a-b-c-d");
    }

    #[test]
    fn normalize_catalog_slug_returns_empty_for_non_alnum_only() {
        let slug = normalize_catalog_slug("___---***");
        assert!(slug.is_empty());
    }
}
