use std::{
    collections::hash_map::DefaultHasher,
    hash::{Hash, Hasher},
    time::Duration,
};

use app_assets::AppAssetError;
use app_marketplace::{
    ChangeListingStatusRequest, CreateListingRequest, CreateSalesPlanRequest, ForceUnlistRequest,
    ListingEventSummary, ListingSummary, RestoreListingRequest, SalesPlanSummary,
    UpdateListingRequest, UpdateSalesPlanRequest,
};
use axum::{
    Json, Router,
    extract::{Path, Query, State},
    http::HeaderMap,
    routing::{get, patch, post},
};
use domain_authz::ResourceKind;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::{
    error::ApiError,
    extractors::current_user::{AdminUser, BuyerUser, SellerUser},
    routes::assets::{
        correlation_id_from_headers, ip_address_from_headers, request_id_from_headers,
        require_permission, require_permission_with_request, user_agent_from_headers,
    },
    state::AppState,
};

fn map_asset_error(err: AppAssetError) -> ApiError {
    match err {
        AppAssetError::InvalidInput(msg) => ApiError::bad_request(msg),
        AppAssetError::NotFound => ApiError::not_found("not found"),
        AppAssetError::Forbidden => ApiError::forbidden("forbidden"),
        AppAssetError::Conflict(msg) => ApiError::conflict(msg),
        AppAssetError::Unprocessable(msg) => ApiError::unprocessable_entity(msg),
        AppAssetError::ServiceUnavailable(msg) => ApiError::bad_request(msg),
        AppAssetError::Internal => ApiError::InternalServerError,
    }
}

fn marketplace_service(state: &AppState) -> Result<&app_marketplace::MarketplaceService, ApiError> {
    state
        .marketplace_service
        .as_deref()
        .ok_or(ApiError::InternalServerError)
}

fn listing_public_cache_key(listing_id: Uuid) -> String {
    format!("listing:public:{listing_id}")
}

fn listing_sales_plans_cache_key(listing_id: Uuid) -> String {
    format!("listing:{listing_id}:sales_plans:active")
}

fn sales_plan_active_cache_key(sales_plan_id: Uuid) -> String {
    format!("sales_plan:{sales_plan_id}:active")
}

fn seller_list_cache_key(
    seller_id: Uuid,
    status: Option<&str>,
    page: i64,
    page_size: i64,
) -> String {
    let mut hasher = DefaultHasher::new();
    status.unwrap_or("all").hash(&mut hasher);
    let h = hasher.finish();
    format!(
        "seller:{seller_id}:listings:status:{}:page:{page}:size:{page_size}:filter:{h:x}",
        status.unwrap_or("all")
    )
}

async fn invalidate_listing_caches(state: &AppState, seller_id: Uuid, listing_id: Uuid) {
    if let Some(redis) = &state.redis {
        let _ = redis.del(&listing_public_cache_key(listing_id)).await;
        let _ = redis.del(&listing_sales_plans_cache_key(listing_id)).await;
        let _ = redis
            .cleanup_runtime_keys(&[&format!("seller:{seller_id}:listings:*")])
            .await;
    }
}

async fn invalidate_sales_plan_caches(state: &AppState, listing_id: Uuid, sales_plan_id: Uuid) {
    if let Some(redis) = &state.redis {
        let _ = redis.del(&sales_plan_active_cache_key(sales_plan_id)).await;
        let _ = redis.del(&listing_sales_plans_cache_key(listing_id)).await;
    }
}

#[derive(Debug, serde::Deserialize, ToSchema)]
pub struct SellerListQuery {
    pub status: Option<String>,
    pub page: Option<i64>,
    pub page_size: Option<i64>,
}

#[derive(Debug, serde::Deserialize, ToSchema)]
pub struct AdminListQuery {
    pub status: Option<String>,
    pub page: Option<i64>,
    pub page_size: Option<i64>,
}

pub fn seller_listings_router(state: AppState) -> Router<AppState> {
    Router::new()
        .route("/listings", post(create_listing).get(list_seller_listings))
        .route(
            "/listings/{listing_id}",
            patch(update_listing).get(get_seller_listing),
        )
        .route("/listings/{listing_id}/publish", post(publish_listing))
        .route("/listings/{listing_id}/pause", post(pause_listing))
        .route("/listings/{listing_id}/archive", post(archive_listing))
        .route(
            "/listings/{listing_id}/sales-plans",
            post(create_sales_plan).get(list_seller_sales_plans),
        )
        .route("/sales-plans/{sales_plan_id}", patch(update_sales_plan))
        .route(
            "/sales-plans/{sales_plan_id}/activate",
            post(activate_sales_plan),
        )
        .route("/sales-plans/{sales_plan_id}/pause", post(pause_sales_plan))
        .route(
            "/sales-plans/{sales_plan_id}/archive",
            post(archive_sales_plan),
        )
        .with_state(state)
}

pub fn public_listings_router(state: AppState) -> Router<AppState> {
    Router::new()
        .route("/listings/{listing_id}", get(get_public_listing))
        .route(
            "/listings/{listing_id}/sales-plans",
            get(get_public_listing_sales_plans),
        )
        .route("/sales-plans/{sales_plan_id}", get(get_public_sales_plan))
        .with_state(state)
}

pub fn buyer_listings_router(state: AppState) -> Router<AppState> {
    Router::new()
        .route("/listings/{listing_id}", get(get_buyer_listing))
        .route(
            "/listings/{listing_id}/sales-plans",
            get(get_buyer_listing_sales_plans),
        )
        .route("/sales-plans/{sales_plan_id}", get(get_buyer_sales_plan))
        .with_state(state)
}

pub fn admin_listings_router(state: AppState) -> Router<AppState> {
    Router::new()
        .route("/listings", get(list_admin_listings))
        .route("/listings/{listing_id}", get(get_admin_listing))
        .route(
            "/listings/{listing_id}/events",
            get(list_admin_listing_events),
        )
        .route(
            "/listings/{listing_id}/force-unlist",
            post(force_unlist_listing),
        )
        .route("/listings/{listing_id}/restore", post(restore_listing))
        .with_state(state)
}

#[utoipa::path(post, path = "/api/v1/seller/listings", tag = "listings", security(("bearerAuth" = [])), request_body = CreateListingRequest, responses((status=200, body=ListingSummary)))]
pub async fn create_listing(
    State(state): State<AppState>,
    SellerUser(user): SellerUser,
    headers: HeaderMap,
    Json(req): Json<CreateListingRequest>,
) -> Result<Json<ListingSummary>, ApiError> {
    let request_id = request_id_from_headers(&headers);
    let correlation_id = correlation_id_from_headers(&headers);
    let ip = ip_address_from_headers(&headers);
    let ua = user_agent_from_headers(&headers);
    require_permission_with_request(
        &state,
        &user,
        "listing:create",
        ResourceKind::Listing,
        None,
        request_id.clone(),
        correlation_id.clone(),
        ip,
        ua,
    )
    .await?;

    if let Some(redis) = &state.redis {
        let rate_key = format!("rate:listing:create:{}", user.user_id);
        let current = redis
            .incr_with_ttl(&rate_key, Duration::from_secs(60))
            .await
            .map_err(|_| ApiError::InternalServerError)?;
        if current > 30 {
            return Err(ApiError::too_many_requests("listing create rate limited"));
        }
        let reserve_key = format!("listing:slug_reserved:{}", req.slug);
        let ok = redis
            .set_nx_ex(
                &reserve_key,
                &user.user_id.to_string(),
                Duration::from_secs(60),
            )
            .await
            .map_err(|_| ApiError::InternalServerError)?;
        if !ok {
            return Err(ApiError::conflict("slug is temporarily reserved"));
        }
    }

    let idempotency_key = headers
        .get("Idempotency-Key")
        .or_else(|| headers.get("idempotency-key"))
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(ToOwned::to_owned);

    let out = marketplace_service(&state)?
        .create_listing(
            user.user_id,
            req,
            idempotency_key,
            request_id,
            correlation_id,
        )
        .await
        .map_err(map_asset_error)?;
    invalidate_listing_caches(&state, user.user_id, out.id).await;
    Ok(Json(out))
}

#[utoipa::path(patch, path = "/api/v1/seller/listings/{listing_id}", tag = "listings", security(("bearerAuth" = [])), params(("listing_id"=Uuid, Path)), request_body = UpdateListingRequest, responses((status=200, body=ListingSummary)))]
pub async fn update_listing(
    State(state): State<AppState>,
    SellerUser(user): SellerUser,
    headers: HeaderMap,
    Path(listing_id): Path<Uuid>,
    Json(req): Json<UpdateListingRequest>,
) -> Result<Json<ListingSummary>, ApiError> {
    require_permission(
        &state,
        &user,
        "listing:update_own",
        ResourceKind::Listing,
        Some(listing_id),
    )
    .await?;
    let request_id = request_id_from_headers(&headers);
    let correlation_id = correlation_id_from_headers(&headers);
    let out = marketplace_service(&state)?
        .update_listing(user.user_id, listing_id, req, request_id, correlation_id)
        .await
        .map_err(map_asset_error)?;
    invalidate_listing_caches(&state, user.user_id, listing_id).await;
    Ok(Json(out))
}

#[utoipa::path(get, path = "/api/v1/seller/listings", tag = "listings", security(("bearerAuth" = [])), responses((status=200, body=[ListingSummary])))]
pub async fn list_seller_listings(
    State(state): State<AppState>,
    SellerUser(user): SellerUser,
    Query(q): Query<SellerListQuery>,
) -> Result<Json<Vec<ListingSummary>>, ApiError> {
    require_permission(
        &state,
        &user,
        "listing:read_own",
        ResourceKind::Listing,
        None,
    )
    .await?;
    let page = q.page.unwrap_or(1).max(1);
    let page_size = q.page_size.unwrap_or(20).clamp(1, 100);

    let cache_key = seller_list_cache_key(user.user_id, q.status.as_deref(), page, page_size);
    if let Some(redis) = &state.redis
        && let Some(cached) = redis
            .get_string(&cache_key)
            .await
            .map_err(|_| ApiError::InternalServerError)?
    {
        let parsed: Vec<ListingSummary> =
            serde_json::from_str(&cached).map_err(|_| ApiError::InternalServerError)?;
        return Ok(Json(parsed));
    }

    let out = marketplace_service(&state)?
        .list_seller_listings(user.user_id, q.status, page, page_size)
        .await
        .map_err(map_asset_error)?;

    if let Some(redis) = &state.redis
        && let Ok(data) = serde_json::to_string(&out)
    {
        let _ = redis
            .set_string_ex(&cache_key, &data, Duration::from_secs(60))
            .await;
    }
    Ok(Json(out))
}

#[utoipa::path(get, path = "/api/v1/seller/listings/{listing_id}", tag = "listings", security(("bearerAuth" = [])), params(("listing_id"=Uuid, Path)), responses((status=200, body=ListingSummary)))]
pub async fn get_seller_listing(
    State(state): State<AppState>,
    SellerUser(user): SellerUser,
    Path(listing_id): Path<Uuid>,
) -> Result<Json<ListingSummary>, ApiError> {
    require_permission(
        &state,
        &user,
        "listing:read_own",
        ResourceKind::Listing,
        Some(listing_id),
    )
    .await?;
    let out = marketplace_service(&state)?
        .get_seller_listing(user.user_id, listing_id)
        .await
        .map_err(map_asset_error)?;
    Ok(Json(out))
}

#[utoipa::path(post, path = "/api/v1/seller/listings/{listing_id}/publish", tag = "listings", security(("bearerAuth" = [])), params(("listing_id"=Uuid, Path)), request_body = ChangeListingStatusRequest, responses((status=200, body=ListingSummary)))]
pub async fn publish_listing(
    State(state): State<AppState>,
    SellerUser(user): SellerUser,
    headers: HeaderMap,
    Path(listing_id): Path<Uuid>,
    Json(req): Json<ChangeListingStatusRequest>,
) -> Result<Json<ListingSummary>, ApiError> {
    require_permission(
        &state,
        &user,
        "listing:publish_own",
        ResourceKind::Listing,
        Some(listing_id),
    )
    .await?;
    if let Some(redis) = &state.redis {
        let lock_key = format!("listing:publish_lock:{listing_id}");
        let accepted = redis
            .set_nx_ex(
                &lock_key,
                &user.user_id.to_string(),
                Duration::from_secs(60),
            )
            .await
            .map_err(|_| ApiError::InternalServerError)?;
        if !accepted {
            return Err(ApiError::conflict("listing publish in progress"));
        }
    }
    let request_id = request_id_from_headers(&headers);
    let correlation_id = correlation_id_from_headers(&headers);
    let out = marketplace_service(&state)?
        .publish_listing(user.user_id, listing_id, req, request_id, correlation_id)
        .await
        .map_err(map_asset_error)?;
    invalidate_listing_caches(&state, user.user_id, listing_id).await;
    Ok(Json(out))
}

#[utoipa::path(post, path = "/api/v1/seller/listings/{listing_id}/pause", tag = "listings", security(("bearerAuth" = [])), params(("listing_id"=Uuid, Path)), request_body = ChangeListingStatusRequest, responses((status=200, body=ListingSummary)))]
pub async fn pause_listing(
    State(state): State<AppState>,
    SellerUser(user): SellerUser,
    headers: HeaderMap,
    Path(listing_id): Path<Uuid>,
    Json(req): Json<ChangeListingStatusRequest>,
) -> Result<Json<ListingSummary>, ApiError> {
    require_permission(
        &state,
        &user,
        "listing:pause_own",
        ResourceKind::Listing,
        Some(listing_id),
    )
    .await?;
    let request_id = request_id_from_headers(&headers);
    let correlation_id = correlation_id_from_headers(&headers);
    let out = marketplace_service(&state)?
        .pause_listing(user.user_id, listing_id, req, request_id, correlation_id)
        .await
        .map_err(map_asset_error)?;
    invalidate_listing_caches(&state, user.user_id, listing_id).await;
    Ok(Json(out))
}

#[utoipa::path(post, path = "/api/v1/seller/listings/{listing_id}/archive", tag = "listings", security(("bearerAuth" = [])), params(("listing_id"=Uuid, Path)), request_body = ChangeListingStatusRequest, responses((status=200, body=ListingSummary)))]
pub async fn archive_listing(
    State(state): State<AppState>,
    SellerUser(user): SellerUser,
    headers: HeaderMap,
    Path(listing_id): Path<Uuid>,
    Json(req): Json<ChangeListingStatusRequest>,
) -> Result<Json<ListingSummary>, ApiError> {
    require_permission(
        &state,
        &user,
        "listing:archive_own",
        ResourceKind::Listing,
        Some(listing_id),
    )
    .await?;
    let request_id = request_id_from_headers(&headers);
    let correlation_id = correlation_id_from_headers(&headers);
    let out = marketplace_service(&state)?
        .archive_listing(user.user_id, listing_id, req, request_id, correlation_id)
        .await
        .map_err(map_asset_error)?;
    invalidate_listing_caches(&state, user.user_id, listing_id).await;
    Ok(Json(out))
}

#[utoipa::path(post, path = "/api/v1/seller/listings/{listing_id}/sales-plans", tag = "listings", security(("bearerAuth" = [])), params(("listing_id"=Uuid, Path)), request_body = CreateSalesPlanRequest, responses((status=200, body=SalesPlanSummary)))]
pub async fn create_sales_plan(
    State(state): State<AppState>,
    SellerUser(user): SellerUser,
    headers: HeaderMap,
    Path(listing_id): Path<Uuid>,
    Json(req): Json<CreateSalesPlanRequest>,
) -> Result<Json<SalesPlanSummary>, ApiError> {
    require_permission(
        &state,
        &user,
        "sales_plan:create_own",
        ResourceKind::SalesPlan,
        None,
    )
    .await?;

    let idempotency_key = headers
        .get("Idempotency-Key")
        .or_else(|| headers.get("idempotency-key"))
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(ToOwned::to_owned);

    let request_id = request_id_from_headers(&headers);
    let correlation_id = correlation_id_from_headers(&headers);
    let out = marketplace_service(&state)?
        .create_sales_plan(
            user.user_id,
            listing_id,
            req,
            idempotency_key,
            request_id,
            correlation_id,
        )
        .await
        .map_err(map_asset_error)?;
    invalidate_sales_plan_caches(&state, listing_id, out.id).await;
    Ok(Json(out))
}

#[utoipa::path(get, path = "/api/v1/seller/listings/{listing_id}/sales-plans", tag = "listings", security(("bearerAuth" = [])), params(("listing_id"=Uuid, Path)), responses((status=200, body=[SalesPlanSummary])))]
pub async fn list_seller_sales_plans(
    State(state): State<AppState>,
    SellerUser(user): SellerUser,
    Path(listing_id): Path<Uuid>,
) -> Result<Json<Vec<SalesPlanSummary>>, ApiError> {
    require_permission(
        &state,
        &user,
        "listing:read_own",
        ResourceKind::Listing,
        Some(listing_id),
    )
    .await?;
    let out = marketplace_service(&state)?
        .list_seller_sales_plans(user.user_id, listing_id)
        .await
        .map_err(map_asset_error)?;
    Ok(Json(out))
}

#[utoipa::path(patch, path = "/api/v1/seller/sales-plans/{sales_plan_id}", tag = "listings", security(("bearerAuth" = [])), params(("sales_plan_id"=Uuid, Path)), request_body = UpdateSalesPlanRequest, responses((status=200, body=SalesPlanSummary)))]
pub async fn update_sales_plan(
    State(state): State<AppState>,
    SellerUser(user): SellerUser,
    headers: HeaderMap,
    Path(sales_plan_id): Path<Uuid>,
    Json(req): Json<UpdateSalesPlanRequest>,
) -> Result<Json<SalesPlanSummary>, ApiError> {
    require_permission(
        &state,
        &user,
        "sales_plan:update_own",
        ResourceKind::SalesPlan,
        Some(sales_plan_id),
    )
    .await?;
    if let Some(redis) = &state.redis {
        let lock_key = format!("sales_plan:update_lock:{sales_plan_id}");
        let accepted = redis
            .set_nx_ex(
                &lock_key,
                &user.user_id.to_string(),
                Duration::from_secs(60),
            )
            .await
            .map_err(|_| ApiError::InternalServerError)?;
        if !accepted {
            return Err(ApiError::conflict("sales plan update in progress"));
        }
    }
    let request_id = request_id_from_headers(&headers);
    let correlation_id = correlation_id_from_headers(&headers);
    let out = marketplace_service(&state)?
        .update_sales_plan(user.user_id, sales_plan_id, req, request_id, correlation_id)
        .await
        .map_err(map_asset_error)?;
    invalidate_sales_plan_caches(&state, out.listing_id, sales_plan_id).await;
    Ok(Json(out))
}

#[utoipa::path(post, path = "/api/v1/seller/sales-plans/{sales_plan_id}/activate", tag = "listings", security(("bearerAuth" = [])), params(("sales_plan_id"=Uuid, Path)), responses((status=200, body=SalesPlanSummary)))]
pub async fn activate_sales_plan(
    State(state): State<AppState>,
    SellerUser(user): SellerUser,
    headers: HeaderMap,
    Path(sales_plan_id): Path<Uuid>,
) -> Result<Json<SalesPlanSummary>, ApiError> {
    require_permission(
        &state,
        &user,
        "sales_plan:activate_own",
        ResourceKind::SalesPlan,
        Some(sales_plan_id),
    )
    .await?;
    let request_id = request_id_from_headers(&headers);
    let correlation_id = correlation_id_from_headers(&headers);
    let out = marketplace_service(&state)?
        .activate_sales_plan(user.user_id, sales_plan_id, request_id, correlation_id)
        .await
        .map_err(map_asset_error)?;
    invalidate_sales_plan_caches(&state, out.listing_id, sales_plan_id).await;
    Ok(Json(out))
}

#[utoipa::path(post, path = "/api/v1/seller/sales-plans/{sales_plan_id}/pause", tag = "listings", security(("bearerAuth" = [])), params(("sales_plan_id"=Uuid, Path)), responses((status=200, body=SalesPlanSummary)))]
pub async fn pause_sales_plan(
    State(state): State<AppState>,
    SellerUser(user): SellerUser,
    headers: HeaderMap,
    Path(sales_plan_id): Path<Uuid>,
) -> Result<Json<SalesPlanSummary>, ApiError> {
    require_permission(
        &state,
        &user,
        "sales_plan:pause_own",
        ResourceKind::SalesPlan,
        Some(sales_plan_id),
    )
    .await?;
    let request_id = request_id_from_headers(&headers);
    let correlation_id = correlation_id_from_headers(&headers);
    let out = marketplace_service(&state)?
        .pause_sales_plan(user.user_id, sales_plan_id, request_id, correlation_id)
        .await
        .map_err(map_asset_error)?;
    invalidate_sales_plan_caches(&state, out.listing_id, sales_plan_id).await;
    Ok(Json(out))
}

#[utoipa::path(post, path = "/api/v1/seller/sales-plans/{sales_plan_id}/archive", tag = "listings", security(("bearerAuth" = [])), params(("sales_plan_id"=Uuid, Path)), responses((status=200, body=SalesPlanSummary)))]
pub async fn archive_sales_plan(
    State(state): State<AppState>,
    SellerUser(user): SellerUser,
    headers: HeaderMap,
    Path(sales_plan_id): Path<Uuid>,
) -> Result<Json<SalesPlanSummary>, ApiError> {
    require_permission(
        &state,
        &user,
        "sales_plan:archive_own",
        ResourceKind::SalesPlan,
        Some(sales_plan_id),
    )
    .await?;
    let request_id = request_id_from_headers(&headers);
    let correlation_id = correlation_id_from_headers(&headers);
    let out = marketplace_service(&state)?
        .archive_sales_plan(user.user_id, sales_plan_id, request_id, correlation_id)
        .await
        .map_err(map_asset_error)?;
    invalidate_sales_plan_caches(&state, out.listing_id, sales_plan_id).await;
    Ok(Json(out))
}

#[utoipa::path(get, path = "/api/v1/listings/{listing_id}", tag = "public-listings", params(("listing_id"=Uuid, Path)), responses((status=200, body=ListingSummary)))]
pub async fn get_public_listing(
    State(state): State<AppState>,
    Path(listing_id): Path<Uuid>,
) -> Result<Json<ListingSummary>, ApiError> {
    if let Some(redis) = &state.redis
        && let Some(cached) = redis
            .get_string(&listing_public_cache_key(listing_id))
            .await
            .map_err(|_| ApiError::InternalServerError)?
    {
        let parsed: ListingSummary =
            serde_json::from_str(&cached).map_err(|_| ApiError::InternalServerError)?;
        return Ok(Json(parsed));
    }
    let out = marketplace_service(&state)?
        .get_public_listing(listing_id)
        .await
        .map_err(map_asset_error)?;
    if let Some(redis) = &state.redis
        && let Ok(data) = serde_json::to_string(&out)
    {
        let _ = redis
            .set_string_ex(
                &listing_public_cache_key(listing_id),
                &data,
                Duration::from_secs(300),
            )
            .await;
    }
    Ok(Json(out))
}

#[utoipa::path(get, path = "/api/v1/listings/{listing_id}/sales-plans", tag = "public-listings", params(("listing_id"=Uuid, Path)), responses((status=200, body=[SalesPlanSummary])))]
pub async fn get_public_listing_sales_plans(
    State(state): State<AppState>,
    Path(listing_id): Path<Uuid>,
) -> Result<Json<Vec<SalesPlanSummary>>, ApiError> {
    if let Some(redis) = &state.redis
        && let Some(cached) = redis
            .get_string(&listing_sales_plans_cache_key(listing_id))
            .await
            .map_err(|_| ApiError::InternalServerError)?
    {
        let parsed: Vec<SalesPlanSummary> =
            serde_json::from_str(&cached).map_err(|_| ApiError::InternalServerError)?;
        return Ok(Json(parsed));
    }
    let out = marketplace_service(&state)?
        .get_public_listing_sales_plans(listing_id)
        .await
        .map_err(map_asset_error)?;
    if let Some(redis) = &state.redis
        && let Ok(data) = serde_json::to_string(&out)
    {
        let _ = redis
            .set_string_ex(
                &listing_sales_plans_cache_key(listing_id),
                &data,
                Duration::from_secs(300),
            )
            .await;
    }
    Ok(Json(out))
}

#[utoipa::path(get, path = "/api/v1/sales-plans/{sales_plan_id}", tag = "public-listings", params(("sales_plan_id"=Uuid, Path)), responses((status=200, body=SalesPlanSummary)))]
pub async fn get_public_sales_plan(
    State(state): State<AppState>,
    Path(sales_plan_id): Path<Uuid>,
) -> Result<Json<SalesPlanSummary>, ApiError> {
    if let Some(redis) = &state.redis
        && let Some(cached) = redis
            .get_string(&sales_plan_active_cache_key(sales_plan_id))
            .await
            .map_err(|_| ApiError::InternalServerError)?
    {
        let parsed: SalesPlanSummary =
            serde_json::from_str(&cached).map_err(|_| ApiError::InternalServerError)?;
        return Ok(Json(parsed));
    }
    let out = marketplace_service(&state)?
        .get_public_sales_plan(sales_plan_id)
        .await
        .map_err(map_asset_error)?;
    if let Some(redis) = &state.redis
        && let Ok(data) = serde_json::to_string(&out)
    {
        let _ = redis
            .set_string_ex(
                &sales_plan_active_cache_key(sales_plan_id),
                &data,
                Duration::from_secs(300),
            )
            .await;
    }
    Ok(Json(out))
}

#[utoipa::path(get, path = "/api/v1/buyer/listings/{listing_id}", tag = "buyer-listings", security(("bearerAuth" = [])), params(("listing_id"=Uuid, Path)), responses((status=200, body=ListingSummary)))]
pub async fn get_buyer_listing(
    State(state): State<AppState>,
    BuyerUser(user): BuyerUser,
    Path(listing_id): Path<Uuid>,
) -> Result<Json<ListingSummary>, ApiError> {
    require_permission(
        &state,
        &user,
        "buyer:listing:read",
        ResourceKind::Listing,
        None,
    )
    .await?;
    get_public_listing(State(state), Path(listing_id)).await
}

#[utoipa::path(get, path = "/api/v1/buyer/listings/{listing_id}/sales-plans", tag = "buyer-listings", security(("bearerAuth" = [])), params(("listing_id"=Uuid, Path)), responses((status=200, body=[SalesPlanSummary])))]
pub async fn get_buyer_listing_sales_plans(
    State(state): State<AppState>,
    BuyerUser(user): BuyerUser,
    Path(listing_id): Path<Uuid>,
) -> Result<Json<Vec<SalesPlanSummary>>, ApiError> {
    require_permission(
        &state,
        &user,
        "buyer:listing:read",
        ResourceKind::Listing,
        None,
    )
    .await?;
    get_public_listing_sales_plans(State(state), Path(listing_id)).await
}

#[utoipa::path(get, path = "/api/v1/buyer/sales-plans/{sales_plan_id}", tag = "buyer-listings", security(("bearerAuth" = [])), params(("sales_plan_id"=Uuid, Path)), responses((status=200, body=SalesPlanSummary)))]
pub async fn get_buyer_sales_plan(
    State(state): State<AppState>,
    BuyerUser(user): BuyerUser,
    Path(sales_plan_id): Path<Uuid>,
) -> Result<Json<SalesPlanSummary>, ApiError> {
    require_permission(
        &state,
        &user,
        "buyer:listing:read",
        ResourceKind::Listing,
        None,
    )
    .await?;
    get_public_sales_plan(State(state), Path(sales_plan_id)).await
}

#[utoipa::path(get, path = "/api/v1/admin/listings", tag = "admin-listings", security(("bearerAuth" = [])), responses((status=200, body=[ListingSummary])))]
pub async fn list_admin_listings(
    State(state): State<AppState>,
    AdminUser(user): AdminUser,
    Query(q): Query<AdminListQuery>,
) -> Result<Json<Vec<ListingSummary>>, ApiError> {
    require_permission(
        &state,
        &user,
        "admin:listing:list",
        ResourceKind::Admin,
        None,
    )
    .await?;
    let out = marketplace_service(&state)?
        .list_admin_listings(q.status, q.page.unwrap_or(1), q.page_size.unwrap_or(20))
        .await
        .map_err(map_asset_error)?;
    Ok(Json(out))
}

#[utoipa::path(get, path = "/api/v1/admin/listings/{listing_id}", tag = "admin-listings", security(("bearerAuth" = [])), params(("listing_id"=Uuid, Path)), responses((status=200, body=ListingSummary)))]
pub async fn get_admin_listing(
    State(state): State<AppState>,
    AdminUser(user): AdminUser,
    Path(listing_id): Path<Uuid>,
) -> Result<Json<ListingSummary>, ApiError> {
    require_permission(
        &state,
        &user,
        "admin:listing:read",
        ResourceKind::Admin,
        None,
    )
    .await?;
    let out = marketplace_service(&state)?
        .get_admin_listing(listing_id)
        .await
        .map_err(map_asset_error)?;
    Ok(Json(out))
}

#[utoipa::path(get, path = "/api/v1/admin/listings/{listing_id}/events", tag = "admin-listings", security(("bearerAuth" = [])), params(("listing_id"=Uuid, Path)), responses((status=200, body=[ListingEventSummary])))]
pub async fn list_admin_listing_events(
    State(state): State<AppState>,
    AdminUser(user): AdminUser,
    Path(listing_id): Path<Uuid>,
) -> Result<Json<Vec<ListingEventSummary>>, ApiError> {
    require_permission(
        &state,
        &user,
        "admin:listing:read",
        ResourceKind::Admin,
        None,
    )
    .await?;
    let out = marketplace_service(&state)?
        .list_admin_listing_events(listing_id)
        .await
        .map_err(map_asset_error)?;
    Ok(Json(out))
}

#[utoipa::path(post, path = "/api/v1/admin/listings/{listing_id}/force-unlist", tag = "admin-listings", security(("bearerAuth" = [])), params(("listing_id"=Uuid, Path)), request_body = ForceUnlistRequest, responses((status=200, body=ListingSummary)))]
pub async fn force_unlist_listing(
    State(state): State<AppState>,
    AdminUser(user): AdminUser,
    headers: HeaderMap,
    Path(listing_id): Path<Uuid>,
    Json(req): Json<ForceUnlistRequest>,
) -> Result<Json<ListingSummary>, ApiError> {
    let request_id = request_id_from_headers(&headers);
    let correlation_id = correlation_id_from_headers(&headers);
    require_permission_with_request(
        &state,
        &user,
        "admin:listing:force_unlist",
        ResourceKind::Admin,
        None,
        request_id.clone(),
        correlation_id.clone(),
        ip_address_from_headers(&headers),
        user_agent_from_headers(&headers),
    )
    .await?;
    let out = marketplace_service(&state)?
        .force_unlist_listing(user.user_id, listing_id, req, request_id, correlation_id)
        .await
        .map_err(map_asset_error)?;
    invalidate_listing_caches(&state, out.seller_id, listing_id).await;
    Ok(Json(out))
}

#[utoipa::path(post, path = "/api/v1/admin/listings/{listing_id}/restore", tag = "admin-listings", security(("bearerAuth" = [])), params(("listing_id"=Uuid, Path)), request_body = RestoreListingRequest, responses((status=200, body=ListingSummary)))]
pub async fn restore_listing(
    State(state): State<AppState>,
    AdminUser(user): AdminUser,
    headers: HeaderMap,
    Path(listing_id): Path<Uuid>,
    Json(req): Json<RestoreListingRequest>,
) -> Result<Json<ListingSummary>, ApiError> {
    let request_id = request_id_from_headers(&headers);
    let correlation_id = correlation_id_from_headers(&headers);
    require_permission_with_request(
        &state,
        &user,
        "admin:listing:restore",
        ResourceKind::Admin,
        None,
        request_id.clone(),
        correlation_id.clone(),
        ip_address_from_headers(&headers),
        user_agent_from_headers(&headers),
    )
    .await?;
    let out = marketplace_service(&state)?
        .restore_listing(user.user_id, listing_id, req, request_id, correlation_id)
        .await
        .map_err(map_asset_error)?;
    invalidate_listing_caches(&state, out.seller_id, listing_id).await;
    Ok(Json(out))
}
