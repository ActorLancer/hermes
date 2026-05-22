use app_marketplace::{
    CatalogCurationSummary, CatalogError, CatalogFacets, CatalogHideProductRequest,
    CatalogIndexJobSummary, CatalogMarketplaceMetrics, CatalogProductCard, CatalogProductDetail,
    CatalogPublicProfileUpsertRequest, CatalogPurchaseIntentRequest, CatalogPurchaseIntentResponse,
    CatalogRestoreProductRequest, CatalogSearchQuery, CatalogSearchResponse,
    CatalogSellerPublicProfile, CatalogTagSummary, CatalogTrackingContext, normalize_catalog_slug,
};
use axum::{
    Json, Router,
    extract::{Path, Query, State},
    http::HeaderMap,
    routing::{get, post, put},
};
use domain_authz::ResourceKind;
use serde::{Deserialize, Serialize};
use serde_json::json;
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use crate::{
    error::ApiError,
    extractors::current_user::{AdminUser, BuyerUser, OptionalAuthenticatedUser, SellerUser},
    routes::assets::require_permission,
    state::AppState,
};

fn map_catalog_error(err: CatalogError) -> ApiError {
    let catalog_error_code = err.code().to_string();
    let api_error = match err {
        CatalogError::InvalidInput(msg) => ApiError::bad_request(msg),
        CatalogError::NotFound => ApiError::not_found("not found"),
        CatalogError::Forbidden => ApiError::forbidden("forbidden"),
        CatalogError::Conflict(msg) => ApiError::conflict(msg),
        CatalogError::Unprocessable(msg) => ApiError::unprocessable_entity(msg),
        CatalogError::ServiceUnavailable(msg) => ApiError::bad_request(msg),
        CatalogError::Internal => ApiError::InternalServerError,
        CatalogError::PublicProductNotFound => ApiError::not_found("product not found"),
        CatalogError::SellerProfileNotFound => ApiError::not_found("seller profile not found"),
        CatalogError::SalesPlanNotFound => ApiError::not_found("sales plan not found"),
        CatalogError::SellerProductNotFound => ApiError::not_found("seller product not found"),
        CatalogError::AdminProductNotFound => ApiError::not_found("product not found"),
        CatalogError::ListingContextNotFound => ApiError::not_found("listing not found"),
        CatalogError::PurchasePlanProductMismatch => {
            ApiError::forbidden("sales plan does not belong to product")
        }
        CatalogError::PurchaseSalesPlanInactive => ApiError::bad_request("sales plan inactive"),
        CatalogError::PurchaseSelfForbidden => {
            ApiError::forbidden("buyer cannot purchase own product")
        }
        CatalogError::PurchaseBuyerInactive => ApiError::forbidden("buyer is not active"),
        CatalogError::PurchaseBuyerEmailNotVerified => {
            ApiError::forbidden("buyer email is not verified")
        }
        CatalogError::PurchaseListingOffline => ApiError::bad_request("listing offline"),
        CatalogError::PurchaseAssetNotApproved => ApiError::bad_request("asset not approved"),
        CatalogError::PurchaseAssetNotSellable => ApiError::bad_request("asset not sellable"),
        CatalogError::PurchaseAssetVersionInactive => {
            ApiError::bad_request("asset version inactive")
        }
        CatalogError::PurchaseSellerSuspended => ApiError::bad_request("seller suspended"),
        CatalogError::PurchaseQuantityBelowMin => {
            ApiError::bad_request("quantity below minimum purchase quantity")
        }
        CatalogError::PurchaseQuantityExceedsMax => {
            ApiError::bad_request("quantity exceeds maximum purchase quantity")
        }
        CatalogError::PriceAmountInvalid => ApiError::unprocessable_entity("invalid price amount"),
        CatalogError::PriceAmountOutOfRange => {
            ApiError::unprocessable_entity("price amount out of range")
        }
        CatalogError::SerializationFailed => ApiError::InternalServerError,
        CatalogError::OutboxOperationFailed => ApiError::InternalServerError,
    };
    api_error.with_details(json!({ "catalog_error_code": catalog_error_code }))
}

fn catalog_service(state: &AppState) -> Result<&app_marketplace::CatalogService, ApiError> {
    state
        .catalog_service
        .as_deref()
        .ok_or(ApiError::InternalServerError)
}

fn header_value(headers: &HeaderMap, name: &str) -> Option<String> {
    headers
        .get(name)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(ToOwned::to_owned)
}

#[derive(Debug, Clone, Deserialize, ToSchema, IntoParams)]
pub struct CatalogProductsQuery {
    pub q: Option<String>,
    pub category: Option<String>,
    #[serde(default)]
    pub tags: Vec<String>,
    pub seller: Option<String>,
    pub delivery_mode: Option<String>,
    pub price_min: Option<i64>,
    pub price_max: Option<i64>,
    pub quality_min: Option<f64>,
    pub chain_verified: Option<bool>,
    pub sample_available: Option<bool>,
    pub preview_available: Option<bool>,
    pub data_region: Option<String>,
    pub data_update_frequency: Option<String>,
    pub sort: Option<String>,
    pub page: Option<i64>,
    pub page_size: Option<i64>,
}

#[derive(Debug, Clone, Deserialize, ToSchema, IntoParams)]
pub struct CatalogTagsQuery {
    #[serde(rename = "type")]
    pub r#type: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct AdminCatalogCategoryUpsertRequest {
    pub code: String,
    pub name: String,
    pub description: Option<String>,
    pub parent_id: Option<Uuid>,
    pub sort_order: Option<i32>,
    pub is_active: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct AdminCatalogTagUpsertRequest {
    pub slug: String,
    pub name: String,
    pub tag_type: String,
    pub usage_count: Option<i32>,
    pub status: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct AdminCatalogCurationUpsertRequest {
    pub curation_key: String,
    pub title: String,
    pub description: Option<String>,
    pub product_id: Uuid,
    pub sort_order: Option<i32>,
    pub status: Option<String>,
    pub starts_at: Option<time::OffsetDateTime>,
    pub ends_at: Option<time::OffsetDateTime>,
}

impl CatalogProductsQuery {
    fn into_search_query(self) -> CatalogSearchQuery {
        CatalogSearchQuery {
            q: self.q,
            category: self.category,
            tags: self
                .tags
                .into_iter()
                .map(|tag| normalize_catalog_slug(&tag))
                .filter(|tag| !tag.is_empty())
                .collect(),
            seller: self.seller,
            delivery_mode: self.delivery_mode,
            price_min: self.price_min,
            price_max: self.price_max,
            quality_min: self.quality_min,
            chain_verified: self.chain_verified,
            sample_available: self.sample_available,
            preview_available: self.preview_available,
            data_region: self.data_region,
            data_update_frequency: self.data_update_frequency,
            sort: self.sort.as_deref().map(parse_sort).unwrap_or_default(),
            page: self.page.unwrap_or(1),
            page_size: self.page_size.unwrap_or(20),
        }
    }
}

fn parse_sort(input: &str) -> app_marketplace::CatalogSearchSort {
    match input {
        "published_desc" => app_marketplace::CatalogSearchSort::PublishedDesc,
        "price_asc" => app_marketplace::CatalogSearchSort::PriceAsc,
        "price_desc" => app_marketplace::CatalogSearchSort::PriceDesc,
        "quality_desc" => app_marketplace::CatalogSearchSort::QualityDesc,
        "trust_desc" => app_marketplace::CatalogSearchSort::TrustDesc,
        "popularity_desc" => app_marketplace::CatalogSearchSort::PopularityDesc,
        "sales_desc" => app_marketplace::CatalogSearchSort::SalesDesc,
        _ => app_marketplace::CatalogSearchSort::Relevance,
    }
}

pub fn public_catalog_router(state: AppState) -> Router<AppState> {
    Router::new()
        .route("/catalog/products", get(list_public_products))
        .route("/catalog/products/{slug}", get(get_public_product_detail))
        .route("/catalog/categories", get(list_public_categories))
        .route("/catalog/tags", get(list_public_tags))
        .route("/catalog/facets", get(get_public_facets))
        .route(
            "/catalog/sellers/{seller_slug}",
            get(get_public_seller_profile),
        )
        .with_state(state)
}

pub fn purchase_intent_router(state: AppState) -> Router<AppState> {
    Router::new()
        .route(
            "/catalog/products/{slug}/purchase-intents",
            post(create_purchase_intent),
        )
        .with_state(state)
}

pub fn me_catalog_router(state: AppState) -> Router<AppState> {
    Router::new()
        .route("/marketplace/favorites", get(list_me_marketplace_favorites))
        .route(
            "/marketplace/favorites/{product_id}",
            post(add_me_marketplace_favorite).delete(remove_me_marketplace_favorite),
        )
        .route(
            "/marketplace/recently-viewed",
            get(list_me_marketplace_recently_viewed),
        )
        .with_state(state)
}

pub fn seller_catalog_router(state: AppState) -> Router<AppState> {
    Router::new()
        .route(
            "/marketplace/products",
            get(list_seller_marketplace_products),
        )
        .route(
            "/marketplace/products/{product_id}",
            get(get_seller_marketplace_product),
        )
        .route(
            "/marketplace/products/{product_id}/metrics",
            get(get_seller_marketplace_product_metrics),
        )
        .route(
            "/marketplace/products/{product_id}/refresh-index",
            post(refresh_seller_marketplace_product_index),
        )
        .route(
            "/public-profile",
            get(get_seller_public_profile).put(upsert_seller_public_profile),
        )
        .with_state(state)
}

pub fn admin_catalog_router(state: AppState) -> Router<AppState> {
    Router::new()
        .route("/catalog/products", get(list_admin_catalog_products))
        .route(
            "/catalog/products/{product_id}",
            get(get_admin_catalog_product),
        )
        .route(
            "/catalog/products/{product_id}/hide",
            post(hide_admin_catalog_product),
        )
        .route(
            "/catalog/products/{product_id}/restore",
            post(restore_admin_catalog_product),
        )
        .route(
            "/catalog/products/{product_id}/refresh-index",
            post(refresh_admin_catalog_product_index),
        )
        .route("/catalog/index-jobs", get(list_admin_catalog_index_jobs))
        .route(
            "/catalog/index-jobs/{job_id}/retry",
            post(retry_admin_catalog_index_job),
        )
        .route("/catalog/categories", get(list_admin_catalog_categories))
        .route("/catalog/categories", post(create_admin_catalog_category))
        .route(
            "/catalog/categories/{category_id}",
            put(update_admin_catalog_category),
        )
        .route("/catalog/tags", get(list_admin_catalog_tags))
        .route("/catalog/tags", post(create_admin_catalog_tag))
        .route("/catalog/tags/{tag_id}", put(update_admin_catalog_tag))
        .route("/catalog/curations", get(list_admin_catalog_curations))
        .route("/catalog/curations", post(create_admin_catalog_curation))
        .route(
            "/catalog/curations/{curation_id}",
            put(update_admin_catalog_curation).delete(delete_admin_catalog_curation),
        )
        .with_state(state)
}

#[utoipa::path(get, path = "/api/v1/public/catalog/products", tag = "catalog-public", params(CatalogProductsQuery), responses((status=200, body=CatalogSearchResponse)))]
pub async fn list_public_products(
    State(state): State<AppState>,
    Query(q): Query<CatalogProductsQuery>,
    OptionalAuthenticatedUser(user): OptionalAuthenticatedUser,
    headers: HeaderMap,
) -> Result<Json<CatalogSearchResponse>, ApiError> {
    let tracking = CatalogTrackingContext {
        user_id: user.map(|u| u.user_id),
        anonymous_id: header_value(&headers, "x-anonymous-id"),
        request_id: header_value(&headers, "x-request-id"),
    };
    let out = catalog_service(&state)?
        .search_public_products(q.into_search_query(), tracking)
        .await
        .map_err(map_catalog_error)?;
    Ok(Json(out))
}

#[utoipa::path(get, path = "/api/v1/public/catalog/products/{slug}", tag = "catalog-public", params(("slug"=String, Path)), responses((status=200, body=CatalogProductDetail)))]
pub async fn get_public_product_detail(
    State(state): State<AppState>,
    Path(slug): Path<String>,
    OptionalAuthenticatedUser(user): OptionalAuthenticatedUser,
    headers: HeaderMap,
) -> Result<Json<CatalogProductDetail>, ApiError> {
    let tracking = CatalogTrackingContext {
        user_id: user.map(|u| u.user_id),
        anonymous_id: header_value(&headers, "x-anonymous-id"),
        request_id: header_value(&headers, "x-request-id"),
    };
    let out = catalog_service(&state)?
        .get_public_product_by_slug(&slug, tracking)
        .await
        .map_err(map_catalog_error)?;
    Ok(Json(out))
}

#[utoipa::path(get, path = "/api/v1/public/catalog/categories", tag = "catalog-public", responses((status=200, body=[app_marketplace::CatalogCategorySummary])))]
pub async fn list_public_categories(
    State(state): State<AppState>,
) -> Result<Json<Vec<app_marketplace::CatalogCategorySummary>>, ApiError> {
    let out = catalog_service(&state)?
        .list_public_categories()
        .await
        .map_err(map_catalog_error)?;
    Ok(Json(out))
}

#[utoipa::path(get, path = "/api/v1/public/catalog/tags", tag = "catalog-public", params(CatalogTagsQuery), responses((status=200, body=[CatalogTagSummary])))]
pub async fn list_public_tags(
    State(state): State<AppState>,
    Query(query): Query<CatalogTagsQuery>,
) -> Result<Json<Vec<CatalogTagSummary>>, ApiError> {
    let out = catalog_service(&state)?
        .list_public_tags(query.r#type.as_deref())
        .await
        .map_err(map_catalog_error)?;
    Ok(Json(out))
}

#[utoipa::path(get, path = "/api/v1/public/catalog/facets", tag = "catalog-public", params(CatalogProductsQuery), responses((status=200, body=CatalogFacets)))]
pub async fn get_public_facets(
    State(state): State<AppState>,
    Query(q): Query<CatalogProductsQuery>,
) -> Result<Json<CatalogFacets>, ApiError> {
    let out = catalog_service(&state)?
        .get_public_facets(q.into_search_query())
        .await
        .map_err(map_catalog_error)?;
    Ok(Json(out))
}

#[utoipa::path(get, path = "/api/v1/public/catalog/sellers/{seller_slug}", tag = "catalog-public", params(("seller_slug"=String, Path)), responses((status=200, body=CatalogSellerPublicProfile)))]
pub async fn get_public_seller_profile(
    State(state): State<AppState>,
    Path(seller_slug): Path<String>,
) -> Result<Json<CatalogSellerPublicProfile>, ApiError> {
    let out = catalog_service(&state)?
        .list_public_seller_profile(&seller_slug)
        .await
        .map_err(map_catalog_error)?;
    Ok(Json(out))
}

#[utoipa::path(post, path = "/api/v1/catalog/products/{slug}/purchase-intents", tag = "catalog-purchase", security(("bearerAuth"=[])), params(("slug"=String, Path)), request_body=CatalogPurchaseIntentRequest, responses((status=200, body=CatalogPurchaseIntentResponse)))]
pub async fn create_purchase_intent(
    State(state): State<AppState>,
    BuyerUser(user): BuyerUser,
    Path(slug): Path<String>,
    headers: HeaderMap,
    Json(req): Json<CatalogPurchaseIntentRequest>,
) -> Result<Json<CatalogPurchaseIntentResponse>, ApiError> {
    require_permission(
        &state,
        &user,
        "catalog:purchase_intent",
        ResourceKind::Catalog,
        None,
    )
    .await?;
    let out = catalog_service(&state)?
        .create_purchase_intent(
            user.user_id,
            &slug,
            req,
            header_value(&headers, "x-request-id"),
        )
        .await
        .map_err(map_catalog_error)?;
    Ok(Json(out))
}

#[utoipa::path(get, path = "/api/v1/me/marketplace/favorites", tag = "catalog-me", security(("bearerAuth"=[])), responses((status=200, body=[app_marketplace::CatalogFavoriteSummary])))]
pub async fn list_me_marketplace_favorites(
    State(state): State<AppState>,
    BuyerUser(user): BuyerUser,
) -> Result<Json<Vec<app_marketplace::CatalogFavoriteSummary>>, ApiError> {
    require_permission(
        &state,
        &user,
        "catalog:favorite_read",
        ResourceKind::Catalog,
        None,
    )
    .await?;
    let out = catalog_service(&state)?
        .list_me_favorites(user.user_id)
        .await
        .map_err(map_catalog_error)?;
    Ok(Json(out))
}

#[utoipa::path(post, path = "/api/v1/me/marketplace/favorites/{product_id}", tag = "catalog-me", security(("bearerAuth"=[])), params(("product_id"=Uuid, Path)), responses((status=200, body=app_marketplace::CatalogFavoriteSummary)))]
pub async fn add_me_marketplace_favorite(
    State(state): State<AppState>,
    BuyerUser(user): BuyerUser,
    Path(product_id): Path<Uuid>,
) -> Result<Json<app_marketplace::CatalogFavoriteSummary>, ApiError> {
    require_permission(
        &state,
        &user,
        "catalog:favorite_write",
        ResourceKind::Catalog,
        Some(product_id),
    )
    .await?;
    let out = catalog_service(&state)?
        .add_me_favorite(user.user_id, product_id)
        .await
        .map_err(map_catalog_error)?;
    Ok(Json(out))
}

#[utoipa::path(delete, path = "/api/v1/me/marketplace/favorites/{product_id}", tag = "catalog-me", security(("bearerAuth"=[])), params(("product_id"=Uuid, Path)), responses((status=200)))]
pub async fn remove_me_marketplace_favorite(
    State(state): State<AppState>,
    BuyerUser(user): BuyerUser,
    Path(product_id): Path<Uuid>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require_permission(
        &state,
        &user,
        "catalog:favorite_write",
        ResourceKind::Catalog,
        Some(product_id),
    )
    .await?;
    catalog_service(&state)?
        .remove_me_favorite(user.user_id, product_id)
        .await
        .map_err(map_catalog_error)?;
    Ok(Json(serde_json::json!({ "ok": true })))
}

#[utoipa::path(get, path = "/api/v1/me/marketplace/recently-viewed", tag = "catalog-me", security(("bearerAuth"=[])), responses((status=200, body=[app_marketplace::CatalogRecentlyViewedSummary])))]
pub async fn list_me_marketplace_recently_viewed(
    State(state): State<AppState>,
    BuyerUser(user): BuyerUser,
) -> Result<Json<Vec<app_marketplace::CatalogRecentlyViewedSummary>>, ApiError> {
    require_permission(
        &state,
        &user,
        "catalog:recently_viewed_read",
        ResourceKind::Catalog,
        None,
    )
    .await?;
    let out = catalog_service(&state)?
        .list_me_recently_viewed(user.user_id)
        .await
        .map_err(map_catalog_error)?;
    Ok(Json(out))
}

#[utoipa::path(get, path = "/api/v1/seller/marketplace/products", tag = "catalog-seller", security(("bearerAuth"=[])), responses((status=200, body=[CatalogProductCard])))]
pub async fn list_seller_marketplace_products(
    State(state): State<AppState>,
    SellerUser(user): SellerUser,
) -> Result<Json<Vec<CatalogProductCard>>, ApiError> {
    require_permission(
        &state,
        &user,
        "catalog:read_own",
        ResourceKind::Catalog,
        None,
    )
    .await?;
    let out = catalog_service(&state)?
        .list_seller_products(user.user_id)
        .await
        .map_err(map_catalog_error)?;
    Ok(Json(out))
}

#[utoipa::path(get, path = "/api/v1/seller/marketplace/products/{product_id}", tag = "catalog-seller", security(("bearerAuth"=[])), params(("product_id"=Uuid, Path)), responses((status=200, body=CatalogProductDetail)))]
pub async fn get_seller_marketplace_product(
    State(state): State<AppState>,
    SellerUser(user): SellerUser,
    Path(product_id): Path<Uuid>,
) -> Result<Json<CatalogProductDetail>, ApiError> {
    require_permission(
        &state,
        &user,
        "catalog:read_own",
        ResourceKind::Catalog,
        Some(product_id),
    )
    .await?;
    let out = catalog_service(&state)?
        .get_seller_product(user.user_id, product_id)
        .await
        .map_err(map_catalog_error)?;
    Ok(Json(out))
}

#[utoipa::path(get, path = "/api/v1/seller/marketplace/products/{product_id}/metrics", tag = "catalog-seller", security(("bearerAuth"=[])), params(("product_id"=Uuid, Path)), responses((status=200, body=CatalogMarketplaceMetrics)))]
pub async fn get_seller_marketplace_product_metrics(
    State(state): State<AppState>,
    SellerUser(user): SellerUser,
    Path(product_id): Path<Uuid>,
) -> Result<Json<CatalogMarketplaceMetrics>, ApiError> {
    require_permission(
        &state,
        &user,
        "catalog:read_own",
        ResourceKind::Catalog,
        Some(product_id),
    )
    .await?;
    let out = catalog_service(&state)?
        .get_seller_metrics(user.user_id, product_id)
        .await
        .map_err(map_catalog_error)?;
    Ok(Json(out))
}

#[utoipa::path(post, path = "/api/v1/seller/marketplace/products/{product_id}/refresh-index", tag = "catalog-seller", security(("bearerAuth"=[])), params(("product_id"=Uuid, Path)), responses((status=200, body=CatalogIndexJobSummary)))]
pub async fn refresh_seller_marketplace_product_index(
    State(state): State<AppState>,
    SellerUser(user): SellerUser,
    Path(product_id): Path<Uuid>,
) -> Result<Json<CatalogIndexJobSummary>, ApiError> {
    require_permission(
        &state,
        &user,
        "catalog:refresh_index",
        ResourceKind::Catalog,
        Some(product_id),
    )
    .await?;
    let product = catalog_service(&state)?
        .get_seller_product(user.user_id, product_id)
        .await
        .map_err(map_catalog_error)?;
    let out = catalog_service(&state)?
        .refresh_index_for_product(product.product.id, "seller_refresh")
        .await
        .map_err(map_catalog_error)?;
    Ok(Json(out))
}

#[utoipa::path(get, path = "/api/v1/seller/public-profile", tag = "catalog-seller", security(("bearerAuth"=[])), responses((status=200, body=CatalogSellerPublicProfile)))]
pub async fn get_seller_public_profile(
    State(state): State<AppState>,
    SellerUser(user): SellerUser,
) -> Result<Json<CatalogSellerPublicProfile>, ApiError> {
    require_permission(
        &state,
        &user,
        "catalog:read_own",
        ResourceKind::Catalog,
        None,
    )
    .await?;
    let out = catalog_service(&state)?
        .get_or_create_seller_public_profile(user.user_id)
        .await
        .map_err(map_catalog_error)?;
    Ok(Json(out))
}

#[utoipa::path(put, path = "/api/v1/seller/public-profile", tag = "catalog-seller", security(("bearerAuth"=[])), request_body=CatalogPublicProfileUpsertRequest, responses((status=200, body=CatalogSellerPublicProfile)))]
pub async fn upsert_seller_public_profile(
    State(state): State<AppState>,
    SellerUser(user): SellerUser,
    Json(req): Json<CatalogPublicProfileUpsertRequest>,
) -> Result<Json<CatalogSellerPublicProfile>, ApiError> {
    require_permission(
        &state,
        &user,
        "catalog:update_own",
        ResourceKind::Catalog,
        None,
    )
    .await?;
    let out = catalog_service(&state)?
        .create_or_update_public_profile(user.user_id, req)
        .await
        .map_err(map_catalog_error)?;
    Ok(Json(out))
}

#[utoipa::path(get, path = "/api/v1/admin/catalog/products", tag = "catalog-admin", security(("bearerAuth"=[])), params(("status"=Option<String>, Query)), responses((status=200, body=[CatalogProductCard])))]
pub async fn list_admin_catalog_products(
    State(state): State<AppState>,
    AdminUser(user): AdminUser,
    Query(q): Query<HashStatusQuery>,
) -> Result<Json<Vec<CatalogProductCard>>, ApiError> {
    require_permission(&state, &user, "catalog:read", ResourceKind::Catalog, None).await?;
    let out = catalog_service(&state)?
        .list_admin_products(q.status)
        .await
        .map_err(map_catalog_error)?;
    Ok(Json(out))
}

#[derive(Debug, Clone, Deserialize, ToSchema, IntoParams)]
pub struct HashStatusQuery {
    pub status: Option<String>,
}

#[utoipa::path(get, path = "/api/v1/admin/catalog/products/{product_id}", tag = "catalog-admin", security(("bearerAuth"=[])), params(("product_id"=Uuid, Path)), responses((status=200, body=CatalogProductDetail)))]
pub async fn get_admin_catalog_product(
    State(state): State<AppState>,
    AdminUser(user): AdminUser,
    Path(product_id): Path<Uuid>,
) -> Result<Json<CatalogProductDetail>, ApiError> {
    require_permission(&state, &user, "catalog:read", ResourceKind::Catalog, None).await?;
    let out = catalog_service(&state)?
        .get_admin_product(product_id)
        .await
        .map_err(map_catalog_error)?;
    Ok(Json(out))
}

#[utoipa::path(post, path = "/api/v1/admin/catalog/products/{product_id}/hide", tag = "catalog-admin", security(("bearerAuth"=[])), params(("product_id"=Uuid, Path)), request_body=CatalogHideProductRequest, responses((status=200, body=CatalogProductCard)))]
pub async fn hide_admin_catalog_product(
    State(state): State<AppState>,
    AdminUser(user): AdminUser,
    Path(product_id): Path<Uuid>,
    Json(req): Json<CatalogHideProductRequest>,
) -> Result<Json<CatalogProductCard>, ApiError> {
    require_permission(
        &state,
        &user,
        "catalog:hide",
        ResourceKind::Catalog,
        Some(product_id),
    )
    .await?;
    let out = catalog_service(&state)?
        .hide_product(product_id, req)
        .await
        .map_err(map_catalog_error)?;
    Ok(Json(out))
}

#[utoipa::path(post, path = "/api/v1/admin/catalog/products/{product_id}/restore", tag = "catalog-admin", security(("bearerAuth"=[])), params(("product_id"=Uuid, Path)), request_body=CatalogRestoreProductRequest, responses((status=200, body=CatalogProductCard)))]
pub async fn restore_admin_catalog_product(
    State(state): State<AppState>,
    AdminUser(user): AdminUser,
    Path(product_id): Path<Uuid>,
    Json(req): Json<CatalogRestoreProductRequest>,
) -> Result<Json<CatalogProductCard>, ApiError> {
    require_permission(
        &state,
        &user,
        "catalog:restore",
        ResourceKind::Catalog,
        Some(product_id),
    )
    .await?;
    let out = catalog_service(&state)?
        .restore_product(product_id, req)
        .await
        .map_err(map_catalog_error)?;
    Ok(Json(out))
}

#[utoipa::path(post, path = "/api/v1/admin/catalog/products/{product_id}/refresh-index", tag = "catalog-admin", security(("bearerAuth"=[])), params(("product_id"=Uuid, Path)), responses((status=200, body=CatalogIndexJobSummary)))]
pub async fn refresh_admin_catalog_product_index(
    State(state): State<AppState>,
    AdminUser(user): AdminUser,
    Path(product_id): Path<Uuid>,
) -> Result<Json<CatalogIndexJobSummary>, ApiError> {
    require_permission(
        &state,
        &user,
        "catalog:index_job_retry",
        ResourceKind::Catalog,
        Some(product_id),
    )
    .await?;
    let out = catalog_service(&state)?
        .refresh_index_for_product(product_id, "admin_refresh")
        .await
        .map_err(map_catalog_error)?;
    Ok(Json(out))
}

#[utoipa::path(get, path = "/api/v1/admin/catalog/index-jobs", tag = "catalog-admin", security(("bearerAuth"=[])), params(("status"=Option<String>, Query)), responses((status=200, body=[CatalogIndexJobSummary])))]
pub async fn list_admin_catalog_index_jobs(
    State(state): State<AppState>,
    AdminUser(user): AdminUser,
    Query(q): Query<HashStatusQuery>,
) -> Result<Json<Vec<CatalogIndexJobSummary>>, ApiError> {
    require_permission(&state, &user, "catalog:read", ResourceKind::Catalog, None).await?;
    let out = catalog_service(&state)?
        .list_index_jobs(q.status)
        .await
        .map_err(map_catalog_error)?;
    Ok(Json(out))
}

#[utoipa::path(post, path = "/api/v1/admin/catalog/index-jobs/{job_id}/retry", tag = "catalog-admin", security(("bearerAuth"=[])), params(("job_id"=Uuid, Path)), responses((status=200, body=CatalogIndexJobSummary)))]
pub async fn retry_admin_catalog_index_job(
    State(state): State<AppState>,
    AdminUser(user): AdminUser,
    Path(job_id): Path<Uuid>,
) -> Result<Json<CatalogIndexJobSummary>, ApiError> {
    require_permission(
        &state,
        &user,
        "catalog:index_job_retry",
        ResourceKind::Catalog,
        None,
    )
    .await?;
    let out = catalog_service(&state)?
        .retry_index_job(job_id)
        .await
        .map_err(map_catalog_error)?;
    Ok(Json(out))
}

#[utoipa::path(get, path = "/api/v1/admin/catalog/categories", tag = "catalog-admin", security(("bearerAuth"=[])), responses((status=200, body=[app_marketplace::CatalogCategorySummary])))]
pub async fn list_admin_catalog_categories(
    State(state): State<AppState>,
    AdminUser(user): AdminUser,
) -> Result<Json<Vec<app_marketplace::CatalogCategorySummary>>, ApiError> {
    require_permission(
        &state,
        &user,
        "catalog:category_manage",
        ResourceKind::Catalog,
        None,
    )
    .await?;
    let out = catalog_service(&state)?
        .list_public_categories()
        .await
        .map_err(map_catalog_error)?;
    Ok(Json(out))
}

#[utoipa::path(post, path = "/api/v1/admin/catalog/categories", tag = "catalog-admin", security(("bearerAuth"=[])), request_body=AdminCatalogCategoryUpsertRequest, responses((status=200, body=app_marketplace::CatalogCategorySummary)))]
pub async fn create_admin_catalog_category(
    State(state): State<AppState>,
    AdminUser(user): AdminUser,
    Json(req): Json<AdminCatalogCategoryUpsertRequest>,
) -> Result<Json<app_marketplace::CatalogCategorySummary>, ApiError> {
    require_permission(
        &state,
        &user,
        "catalog:category_manage",
        ResourceKind::Catalog,
        None,
    )
    .await?;
    let out = catalog_service(&state)?
        .upsert_category(
            None,
            req.code,
            req.name,
            req.description,
            req.parent_id,
            req.sort_order.unwrap_or(0),
            req.is_active.unwrap_or(true),
        )
        .await
        .map_err(map_catalog_error)?;
    Ok(Json(out))
}

#[utoipa::path(put, path = "/api/v1/admin/catalog/categories/{category_id}", tag = "catalog-admin", security(("bearerAuth"=[])), params(("category_id"=Uuid, Path)), request_body=AdminCatalogCategoryUpsertRequest, responses((status=200, body=app_marketplace::CatalogCategorySummary)))]
pub async fn update_admin_catalog_category(
    State(state): State<AppState>,
    AdminUser(user): AdminUser,
    Path(category_id): Path<Uuid>,
    Json(req): Json<AdminCatalogCategoryUpsertRequest>,
) -> Result<Json<app_marketplace::CatalogCategorySummary>, ApiError> {
    require_permission(
        &state,
        &user,
        "catalog:category_manage",
        ResourceKind::Catalog,
        None,
    )
    .await?;
    let out = catalog_service(&state)?
        .upsert_category(
            Some(category_id),
            req.code,
            req.name,
            req.description,
            req.parent_id,
            req.sort_order.unwrap_or(0),
            req.is_active.unwrap_or(true),
        )
        .await
        .map_err(map_catalog_error)?;
    Ok(Json(out))
}

#[utoipa::path(get, path = "/api/v1/admin/catalog/tags", tag = "catalog-admin", security(("bearerAuth"=[])), responses((status=200, body=[CatalogTagSummary])))]
pub async fn list_admin_catalog_tags(
    State(state): State<AppState>,
    AdminUser(user): AdminUser,
) -> Result<Json<Vec<CatalogTagSummary>>, ApiError> {
    require_permission(
        &state,
        &user,
        "catalog:tag_manage",
        ResourceKind::Catalog,
        None,
    )
    .await?;
    let out = catalog_service(&state)?
        .list_public_tags(None)
        .await
        .map_err(map_catalog_error)?;
    Ok(Json(out))
}

#[utoipa::path(post, path = "/api/v1/admin/catalog/tags", tag = "catalog-admin", security(("bearerAuth"=[])), request_body=AdminCatalogTagUpsertRequest, responses((status=200, body=CatalogTagSummary)))]
pub async fn create_admin_catalog_tag(
    State(state): State<AppState>,
    AdminUser(user): AdminUser,
    Json(req): Json<AdminCatalogTagUpsertRequest>,
) -> Result<Json<CatalogTagSummary>, ApiError> {
    require_permission(
        &state,
        &user,
        "catalog:tag_manage",
        ResourceKind::Catalog,
        None,
    )
    .await?;
    let out = catalog_service(&state)?
        .upsert_tag(
            None,
            req.slug,
            req.name,
            req.tag_type,
            req.usage_count.unwrap_or(0),
            req.status.unwrap_or_else(|| "active".to_string()),
        )
        .await
        .map_err(map_catalog_error)?;
    Ok(Json(out))
}

#[utoipa::path(put, path = "/api/v1/admin/catalog/tags/{tag_id}", tag = "catalog-admin", security(("bearerAuth"=[])), params(("tag_id"=Uuid, Path)), request_body=AdminCatalogTagUpsertRequest, responses((status=200, body=CatalogTagSummary)))]
pub async fn update_admin_catalog_tag(
    State(state): State<AppState>,
    AdminUser(user): AdminUser,
    Path(tag_id): Path<Uuid>,
    Json(req): Json<AdminCatalogTagUpsertRequest>,
) -> Result<Json<CatalogTagSummary>, ApiError> {
    require_permission(
        &state,
        &user,
        "catalog:tag_manage",
        ResourceKind::Catalog,
        None,
    )
    .await?;
    let out = catalog_service(&state)?
        .upsert_tag(
            Some(tag_id),
            req.slug,
            req.name,
            req.tag_type,
            req.usage_count.unwrap_or(0),
            req.status.unwrap_or_else(|| "active".to_string()),
        )
        .await
        .map_err(map_catalog_error)?;
    Ok(Json(out))
}

#[utoipa::path(get, path = "/api/v1/admin/catalog/curations", tag = "catalog-admin", security(("bearerAuth"=[])), responses((status=200, body=[CatalogCurationSummary])))]
pub async fn list_admin_catalog_curations(
    State(state): State<AppState>,
    AdminUser(user): AdminUser,
) -> Result<Json<Vec<CatalogCurationSummary>>, ApiError> {
    require_permission(
        &state,
        &user,
        "catalog:curation_manage",
        ResourceKind::Catalog,
        None,
    )
    .await?;
    let out = catalog_service(&state)?
        .list_admin_curations()
        .await
        .map_err(map_catalog_error)?;
    Ok(Json(out))
}

#[utoipa::path(post, path = "/api/v1/admin/catalog/curations", tag = "catalog-admin", security(("bearerAuth"=[])), request_body=AdminCatalogCurationUpsertRequest, responses((status=200, body=CatalogCurationSummary)))]
pub async fn create_admin_catalog_curation(
    State(state): State<AppState>,
    AdminUser(user): AdminUser,
    Json(req): Json<AdminCatalogCurationUpsertRequest>,
) -> Result<Json<CatalogCurationSummary>, ApiError> {
    require_permission(
        &state,
        &user,
        "catalog:curation_manage",
        ResourceKind::Catalog,
        None,
    )
    .await?;
    let out = catalog_service(&state)?
        .upsert_curation(
            None,
            req.curation_key,
            req.title,
            req.description,
            req.product_id,
            req.sort_order.unwrap_or(0),
            req.status.unwrap_or_else(|| "active".to_string()),
            req.starts_at,
            req.ends_at,
            user.user_id,
        )
        .await
        .map_err(map_catalog_error)?;
    Ok(Json(out))
}

#[utoipa::path(put, path = "/api/v1/admin/catalog/curations/{curation_id}", tag = "catalog-admin", security(("bearerAuth"=[])), params(("curation_id"=Uuid, Path)), request_body=AdminCatalogCurationUpsertRequest, responses((status=200, body=CatalogCurationSummary)))]
pub async fn update_admin_catalog_curation(
    State(state): State<AppState>,
    AdminUser(user): AdminUser,
    Path(curation_id): Path<Uuid>,
    Json(req): Json<AdminCatalogCurationUpsertRequest>,
) -> Result<Json<CatalogCurationSummary>, ApiError> {
    require_permission(
        &state,
        &user,
        "catalog:curation_manage",
        ResourceKind::Catalog,
        None,
    )
    .await?;
    let out = catalog_service(&state)?
        .upsert_curation(
            Some(curation_id),
            req.curation_key,
            req.title,
            req.description,
            req.product_id,
            req.sort_order.unwrap_or(0),
            req.status.unwrap_or_else(|| "active".to_string()),
            req.starts_at,
            req.ends_at,
            user.user_id,
        )
        .await
        .map_err(map_catalog_error)?;
    Ok(Json(out))
}

#[utoipa::path(delete, path = "/api/v1/admin/catalog/curations/{curation_id}", tag = "catalog-admin", security(("bearerAuth"=[])), params(("curation_id"=Uuid, Path)), responses((status=200)))]
pub async fn delete_admin_catalog_curation(
    State(state): State<AppState>,
    AdminUser(user): AdminUser,
    Path(curation_id): Path<Uuid>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require_permission(
        &state,
        &user,
        "catalog:curation_manage",
        ResourceKind::Catalog,
        None,
    )
    .await?;
    catalog_service(&state)?
        .delete_curation(curation_id)
        .await
        .map_err(map_catalog_error)?;
    Ok(Json(serde_json::json!({ "ok": true })))
}
