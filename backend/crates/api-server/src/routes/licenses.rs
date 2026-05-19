use app_license::{
    AccessGrantSummary, AppLicenseError, CreateTokenResponse, LicenseEventSummary, LicenseSummary,
    LicenseTokenSummary,
};
use axum::{
    Json, Router,
    extract::{Path, Query, State},
    http::HeaderMap,
    routing::{get, post},
};
use domain_authz::ResourceKind;
use domain_license::LicenseTokenType;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::{
    error::ApiError,
    extractors::current_user::{AdminUser, BuyerUser, SellerUser},
    routes::assets::{
        correlation_id_from_headers, request_id_from_headers, require_permission,
        require_permission_with_request,
    },
    state::AppState,
};

#[derive(Debug, serde::Deserialize, ToSchema)]
pub struct LicenseListQuery {
    pub status: Option<String>,
    pub page: Option<i64>,
    pub page_size: Option<i64>,
}

#[derive(Debug, serde::Deserialize, ToSchema)]
pub struct TokenListQuery {
    pub page: Option<i64>,
    pub page_size: Option<i64>,
}

#[derive(Debug, serde::Deserialize, ToSchema)]
pub struct AccessGrantListQuery {
    pub status: Option<String>,
    pub page: Option<i64>,
    pub page_size: Option<i64>,
}

#[derive(Debug, serde::Deserialize, serde::Serialize, ToSchema)]
pub struct CreateLicenseTokenRequest {
    pub access_grant_id: Option<Uuid>,
    pub token_type: Option<String>,
    pub scopes: Option<Vec<String>>,
}

#[derive(Debug, serde::Deserialize, serde::Serialize, ToSchema)]
pub struct StatusReasonRequest {
    pub reason: Option<String>,
}

fn map_license_error(err: AppLicenseError) -> ApiError {
    match err {
        AppLicenseError::InvalidInput(msg) => ApiError::bad_request(msg),
        AppLicenseError::NotFound => ApiError::not_found("not found"),
        AppLicenseError::Forbidden => ApiError::forbidden("forbidden"),
        AppLicenseError::Conflict(msg) => ApiError::conflict(msg),
        AppLicenseError::Unprocessable(msg) => ApiError::unprocessable_entity(msg),
        AppLicenseError::Unauthorized => ApiError::unauthorized("unauthorized"),
        AppLicenseError::Internal => ApiError::InternalServerError,
    }
}

fn license_service(state: &AppState) -> Result<&app_license::LicenseService, ApiError> {
    state
        .license_service
        .as_deref()
        .ok_or(ApiError::InternalServerError)
}

fn parse_token_type(value: Option<&str>) -> Result<LicenseTokenType, ApiError> {
    match value.unwrap_or("license_access") {
        "license_access" => Ok(LicenseTokenType::LicenseAccess),
        "api_access" => Ok(LicenseTokenType::ApiAccess),
        other => Err(ApiError::bad_request(format!(
            "invalid token_type: {other}"
        ))),
    }
}

pub fn buyer_license_router(state: AppState) -> Router<AppState> {
    Router::new()
        .route("/licenses", get(list_buyer_licenses))
        .route("/licenses/{license_id}", get(get_buyer_license))
        .route(
            "/licenses/{license_id}/access-grants",
            get(list_buyer_access_grants),
        )
        .route("/licenses/{license_id}/tokens", post(create_buyer_token))
        .route("/license-tokens", get(list_buyer_tokens))
        .route(
            "/license-tokens/{token_id}/revoke",
            post(revoke_buyer_token),
        )
        .route(
            "/license-tokens/{token_id}/rotate",
            post(rotate_buyer_token),
        )
        .with_state(state)
}

pub fn seller_license_router(state: AppState) -> Router<AppState> {
    Router::new()
        .route("/licenses", get(list_seller_licenses))
        .route("/licenses/{license_id}", get(get_seller_license))
        .with_state(state)
}

pub fn admin_license_router(state: AppState) -> Router<AppState> {
    Router::new()
        .route("/licenses", get(list_admin_licenses))
        .route("/licenses/{license_id}", get(get_admin_license))
        .route(
            "/licenses/{license_id}/events",
            get(list_admin_license_events),
        )
        .route(
            "/licenses/{license_id}/suspend",
            post(suspend_admin_license),
        )
        .route("/licenses/{license_id}/resume", post(resume_admin_license))
        .route("/licenses/{license_id}/revoke", post(revoke_admin_license))
        .route("/access-grants", get(list_admin_access_grants))
        .route("/access-grants/{grant_id}", get(get_admin_access_grant))
        .route(
            "/access-grants/{grant_id}/suspend",
            post(suspend_admin_access_grant),
        )
        .route(
            "/access-grants/{grant_id}/resume",
            post(resume_admin_access_grant),
        )
        .route(
            "/access-grants/{grant_id}/revoke",
            post(revoke_admin_access_grant),
        )
        .with_state(state)
}

#[utoipa::path(get, path = "/api/v1/licenses", tag = "licenses", security(("bearerAuth" = [])), responses((status=200, body=[LicenseSummary])))]
pub async fn list_buyer_licenses(
    State(state): State<AppState>,
    BuyerUser(user): BuyerUser,
    Query(q): Query<LicenseListQuery>,
) -> Result<Json<Vec<LicenseSummary>>, ApiError> {
    require_permission(
        &state,
        &user,
        "license:read_own",
        ResourceKind::License,
        None,
    )
    .await?;
    let out = license_service(&state)?
        .list_licenses_for_buyer(
            user.user_id,
            q.status,
            q.page.unwrap_or(1),
            q.page_size.unwrap_or(20),
        )
        .await
        .map_err(map_license_error)?;
    Ok(Json(out))
}

#[utoipa::path(get, path = "/api/v1/licenses/{license_id}", tag = "licenses", security(("bearerAuth" = [])), params(("license_id"=Uuid, Path)), responses((status=200, body=LicenseSummary)))]
pub async fn get_buyer_license(
    State(state): State<AppState>,
    BuyerUser(user): BuyerUser,
    Path(license_id): Path<Uuid>,
) -> Result<Json<LicenseSummary>, ApiError> {
    require_permission(
        &state,
        &user,
        "license:read_own",
        ResourceKind::License,
        Some(license_id),
    )
    .await?;
    let out = license_service(&state)?
        .get_license_for_buyer(user.user_id, license_id)
        .await
        .map_err(map_license_error)?;
    Ok(Json(out))
}

#[utoipa::path(get, path = "/api/v1/licenses/{license_id}/access-grants", tag = "access-grants", security(("bearerAuth" = [])), params(("license_id"=Uuid, Path)), responses((status=200, body=[AccessGrantSummary])))]
pub async fn list_buyer_access_grants(
    State(state): State<AppState>,
    BuyerUser(user): BuyerUser,
    Path(license_id): Path<Uuid>,
) -> Result<Json<Vec<AccessGrantSummary>>, ApiError> {
    require_permission(
        &state,
        &user,
        "license:read_own",
        ResourceKind::License,
        Some(license_id),
    )
    .await?;
    let out = license_service(&state)?
        .list_access_grants_for_buyer(user.user_id, license_id)
        .await
        .map_err(map_license_error)?;
    Ok(Json(out))
}

#[utoipa::path(post, path = "/api/v1/licenses/{license_id}/tokens", tag = "license-tokens", security(("bearerAuth" = [])), params(("license_id"=Uuid, Path)), request_body = CreateLicenseTokenRequest, responses((status=200, body=CreateTokenResponse)))]
pub async fn create_buyer_token(
    State(state): State<AppState>,
    BuyerUser(user): BuyerUser,
    Path(license_id): Path<Uuid>,
    Json(req): Json<CreateLicenseTokenRequest>,
) -> Result<Json<CreateTokenResponse>, ApiError> {
    require_permission(
        &state,
        &user,
        "license_token:create_own",
        ResourceKind::License,
        Some(license_id),
    )
    .await?;

    let token_type = parse_token_type(req.token_type.as_deref())?;
    let out = license_service(&state)?
        .create_license_token(
            user.user_id,
            license_id,
            req.access_grant_id,
            token_type,
            req.scopes.unwrap_or_default(),
        )
        .await
        .map_err(map_license_error)?;
    Ok(Json(out))
}

#[utoipa::path(get, path = "/api/v1/license-tokens", tag = "license-tokens", security(("bearerAuth" = [])), responses((status=200, body=[LicenseTokenSummary])))]
pub async fn list_buyer_tokens(
    State(state): State<AppState>,
    BuyerUser(user): BuyerUser,
    Query(q): Query<TokenListQuery>,
) -> Result<Json<Vec<LicenseTokenSummary>>, ApiError> {
    require_permission(
        &state,
        &user,
        "license:read_own",
        ResourceKind::License,
        None,
    )
    .await?;
    let out = license_service(&state)?
        .list_tokens_for_buyer(user.user_id, q.page.unwrap_or(1), q.page_size.unwrap_or(20))
        .await
        .map_err(map_license_error)?;
    Ok(Json(out))
}

#[utoipa::path(post, path = "/api/v1/license-tokens/{token_id}/revoke", tag = "license-tokens", security(("bearerAuth" = [])), params(("token_id"=Uuid, Path)), request_body = StatusReasonRequest, responses((status=200, body=LicenseTokenSummary)))]
pub async fn revoke_buyer_token(
    State(state): State<AppState>,
    BuyerUser(user): BuyerUser,
    Path(token_id): Path<Uuid>,
    Json(req): Json<StatusReasonRequest>,
) -> Result<Json<LicenseTokenSummary>, ApiError> {
    require_permission(
        &state,
        &user,
        "license_token:revoke_own",
        ResourceKind::LicenseToken,
        Some(token_id),
    )
    .await?;
    let out = license_service(&state)?
        .revoke_token(user.user_id, token_id, req.reason, false)
        .await
        .map_err(map_license_error)?;
    Ok(Json(out))
}

#[utoipa::path(post, path = "/api/v1/license-tokens/{token_id}/rotate", tag = "license-tokens", security(("bearerAuth" = [])), params(("token_id"=Uuid, Path)), responses((status=200, body=CreateTokenResponse)))]
pub async fn rotate_buyer_token(
    State(state): State<AppState>,
    BuyerUser(user): BuyerUser,
    Path(token_id): Path<Uuid>,
) -> Result<Json<CreateTokenResponse>, ApiError> {
    require_permission(
        &state,
        &user,
        "license_token:rotate_own",
        ResourceKind::LicenseToken,
        Some(token_id),
    )
    .await?;
    let out = license_service(&state)?
        .rotate_token(user.user_id, token_id, false)
        .await
        .map_err(map_license_error)?;
    Ok(Json(out))
}

#[utoipa::path(get, path = "/api/v1/seller/licenses", tag = "seller-licenses", security(("bearerAuth" = [])), responses((status=200, body=[LicenseSummary])))]
pub async fn list_seller_licenses(
    State(state): State<AppState>,
    SellerUser(user): SellerUser,
    Query(q): Query<LicenseListQuery>,
) -> Result<Json<Vec<LicenseSummary>>, ApiError> {
    require_permission(
        &state,
        &user,
        "seller:license:read_related",
        ResourceKind::License,
        None,
    )
    .await?;
    let out = license_service(&state)?
        .list_licenses_for_seller(
            user.user_id,
            q.status,
            q.page.unwrap_or(1),
            q.page_size.unwrap_or(20),
        )
        .await
        .map_err(map_license_error)?;
    Ok(Json(out))
}

#[utoipa::path(get, path = "/api/v1/seller/licenses/{license_id}", tag = "seller-licenses", security(("bearerAuth" = [])), params(("license_id"=Uuid, Path)), responses((status=200, body=LicenseSummary)))]
pub async fn get_seller_license(
    State(state): State<AppState>,
    SellerUser(user): SellerUser,
    Path(license_id): Path<Uuid>,
) -> Result<Json<LicenseSummary>, ApiError> {
    require_permission(
        &state,
        &user,
        "seller:license:read_related",
        ResourceKind::License,
        Some(license_id),
    )
    .await?;
    let out = license_service(&state)?
        .get_license_for_seller(user.user_id, license_id)
        .await
        .map_err(map_license_error)?;
    Ok(Json(out))
}

#[utoipa::path(get, path = "/api/v1/admin/licenses", tag = "admin-licenses", security(("bearerAuth" = [])), responses((status=200, body=[LicenseSummary])))]
pub async fn list_admin_licenses(
    State(state): State<AppState>,
    AdminUser(user): AdminUser,
    Query(q): Query<LicenseListQuery>,
) -> Result<Json<Vec<LicenseSummary>>, ApiError> {
    require_permission(
        &state,
        &user,
        "admin:license:list",
        ResourceKind::Admin,
        None,
    )
    .await?;
    let out = license_service(&state)?
        .list_licenses_admin(q.status, q.page.unwrap_or(1), q.page_size.unwrap_or(20))
        .await
        .map_err(map_license_error)?;
    Ok(Json(out))
}

#[utoipa::path(get, path = "/api/v1/admin/licenses/{license_id}", tag = "admin-licenses", security(("bearerAuth" = [])), params(("license_id"=Uuid, Path)), responses((status=200, body=LicenseSummary)))]
pub async fn get_admin_license(
    State(state): State<AppState>,
    AdminUser(user): AdminUser,
    Path(license_id): Path<Uuid>,
) -> Result<Json<LicenseSummary>, ApiError> {
    require_permission(
        &state,
        &user,
        "admin:license:read",
        ResourceKind::Admin,
        None,
    )
    .await?;
    let out = license_service(&state)?
        .get_license_admin(license_id)
        .await
        .map_err(map_license_error)?;
    Ok(Json(out))
}

#[utoipa::path(get, path = "/api/v1/admin/licenses/{license_id}/events", tag = "admin-licenses", security(("bearerAuth" = [])), params(("license_id"=Uuid, Path)), responses((status=200, body=[LicenseEventSummary])))]
pub async fn list_admin_license_events(
    State(state): State<AppState>,
    AdminUser(user): AdminUser,
    Path(license_id): Path<Uuid>,
) -> Result<Json<Vec<LicenseEventSummary>>, ApiError> {
    require_permission(
        &state,
        &user,
        "admin:license:read",
        ResourceKind::Admin,
        None,
    )
    .await?;
    let out = license_service(&state)?
        .list_license_events_admin(license_id)
        .await
        .map_err(map_license_error)?;
    Ok(Json(out))
}

#[utoipa::path(post, path = "/api/v1/admin/licenses/{license_id}/suspend", tag = "admin-licenses", security(("bearerAuth" = [])), params(("license_id"=Uuid, Path)), request_body = StatusReasonRequest, responses((status=200, body=LicenseSummary)))]
pub async fn suspend_admin_license(
    State(state): State<AppState>,
    AdminUser(user): AdminUser,
    headers: HeaderMap,
    Path(license_id): Path<Uuid>,
    Json(req): Json<StatusReasonRequest>,
) -> Result<Json<LicenseSummary>, ApiError> {
    let request_id = request_id_from_headers(&headers);
    let correlation_id = correlation_id_from_headers(&headers);
    require_permission_with_request(
        &state,
        &user,
        "admin:license:suspend",
        ResourceKind::Admin,
        None,
        request_id.clone(),
        correlation_id.clone(),
        None,
        None,
    )
    .await?;
    let out = license_service(&state)?
        .suspend_license(
            user.user_id,
            license_id,
            req.reason,
            request_id,
            correlation_id,
        )
        .await
        .map_err(map_license_error)?;
    Ok(Json(out))
}

#[utoipa::path(post, path = "/api/v1/admin/licenses/{license_id}/resume", tag = "admin-licenses", security(("bearerAuth" = [])), params(("license_id"=Uuid, Path)), request_body = StatusReasonRequest, responses((status=200, body=LicenseSummary)))]
pub async fn resume_admin_license(
    State(state): State<AppState>,
    AdminUser(user): AdminUser,
    headers: HeaderMap,
    Path(license_id): Path<Uuid>,
    Json(req): Json<StatusReasonRequest>,
) -> Result<Json<LicenseSummary>, ApiError> {
    let request_id = request_id_from_headers(&headers);
    let correlation_id = correlation_id_from_headers(&headers);
    require_permission_with_request(
        &state,
        &user,
        "admin:license:resume",
        ResourceKind::Admin,
        None,
        request_id.clone(),
        correlation_id.clone(),
        None,
        None,
    )
    .await?;
    let out = license_service(&state)?
        .resume_license(
            user.user_id,
            license_id,
            req.reason,
            request_id,
            correlation_id,
        )
        .await
        .map_err(map_license_error)?;
    Ok(Json(out))
}

#[utoipa::path(post, path = "/api/v1/admin/licenses/{license_id}/revoke", tag = "admin-licenses", security(("bearerAuth" = [])), params(("license_id"=Uuid, Path)), request_body = StatusReasonRequest, responses((status=200, body=LicenseSummary)))]
pub async fn revoke_admin_license(
    State(state): State<AppState>,
    AdminUser(user): AdminUser,
    headers: HeaderMap,
    Path(license_id): Path<Uuid>,
    Json(req): Json<StatusReasonRequest>,
) -> Result<Json<LicenseSummary>, ApiError> {
    let request_id = request_id_from_headers(&headers);
    let correlation_id = correlation_id_from_headers(&headers);
    require_permission_with_request(
        &state,
        &user,
        "admin:license:revoke",
        ResourceKind::Admin,
        None,
        request_id.clone(),
        correlation_id.clone(),
        None,
        None,
    )
    .await?;
    let out = license_service(&state)?
        .revoke_license(
            user.user_id,
            license_id,
            req.reason,
            request_id,
            correlation_id,
        )
        .await
        .map_err(map_license_error)?;
    Ok(Json(out))
}

#[utoipa::path(get, path = "/api/v1/admin/access-grants", tag = "admin-access-grants", security(("bearerAuth" = [])), responses((status=200, body=[AccessGrantSummary])))]
pub async fn list_admin_access_grants(
    State(state): State<AppState>,
    AdminUser(user): AdminUser,
    Query(q): Query<AccessGrantListQuery>,
) -> Result<Json<Vec<AccessGrantSummary>>, ApiError> {
    require_permission(
        &state,
        &user,
        "admin:access_grant:list",
        ResourceKind::Admin,
        None,
    )
    .await?;
    let out = license_service(&state)?
        .list_access_grants_admin(q.status, q.page.unwrap_or(1), q.page_size.unwrap_or(20))
        .await
        .map_err(map_license_error)?;
    Ok(Json(out))
}

#[utoipa::path(get, path = "/api/v1/admin/access-grants/{grant_id}", tag = "admin-access-grants", security(("bearerAuth" = [])), params(("grant_id"=Uuid, Path)), responses((status=200, body=AccessGrantSummary)))]
pub async fn get_admin_access_grant(
    State(state): State<AppState>,
    AdminUser(user): AdminUser,
    Path(grant_id): Path<Uuid>,
) -> Result<Json<AccessGrantSummary>, ApiError> {
    require_permission(
        &state,
        &user,
        "admin:access_grant:read",
        ResourceKind::Admin,
        None,
    )
    .await?;
    let out = license_service(&state)?
        .get_access_grant_admin(grant_id)
        .await
        .map_err(map_license_error)?;
    Ok(Json(out))
}

#[utoipa::path(post, path = "/api/v1/admin/access-grants/{grant_id}/suspend", tag = "admin-access-grants", security(("bearerAuth" = [])), params(("grant_id"=Uuid, Path)), request_body = StatusReasonRequest, responses((status=200, body=AccessGrantSummary)))]
pub async fn suspend_admin_access_grant(
    State(state): State<AppState>,
    AdminUser(user): AdminUser,
    headers: HeaderMap,
    Path(grant_id): Path<Uuid>,
    Json(req): Json<StatusReasonRequest>,
) -> Result<Json<AccessGrantSummary>, ApiError> {
    let request_id = request_id_from_headers(&headers);
    let correlation_id = correlation_id_from_headers(&headers);
    require_permission_with_request(
        &state,
        &user,
        "admin:access_grant:suspend",
        ResourceKind::Admin,
        None,
        request_id.clone(),
        correlation_id.clone(),
        None,
        None,
    )
    .await?;
    let out = license_service(&state)?
        .suspend_access_grant(
            user.user_id,
            grant_id,
            req.reason,
            request_id,
            correlation_id,
        )
        .await
        .map_err(map_license_error)?;
    Ok(Json(out))
}

#[utoipa::path(post, path = "/api/v1/admin/access-grants/{grant_id}/resume", tag = "admin-access-grants", security(("bearerAuth" = [])), params(("grant_id"=Uuid, Path)), request_body = StatusReasonRequest, responses((status=200, body=AccessGrantSummary)))]
pub async fn resume_admin_access_grant(
    State(state): State<AppState>,
    AdminUser(user): AdminUser,
    headers: HeaderMap,
    Path(grant_id): Path<Uuid>,
    Json(req): Json<StatusReasonRequest>,
) -> Result<Json<AccessGrantSummary>, ApiError> {
    let request_id = request_id_from_headers(&headers);
    let correlation_id = correlation_id_from_headers(&headers);
    require_permission_with_request(
        &state,
        &user,
        "admin:access_grant:resume",
        ResourceKind::Admin,
        None,
        request_id.clone(),
        correlation_id.clone(),
        None,
        None,
    )
    .await?;
    let out = license_service(&state)?
        .resume_access_grant(
            user.user_id,
            grant_id,
            req.reason,
            request_id,
            correlation_id,
        )
        .await
        .map_err(map_license_error)?;
    Ok(Json(out))
}

#[utoipa::path(post, path = "/api/v1/admin/access-grants/{grant_id}/revoke", tag = "admin-access-grants", security(("bearerAuth" = [])), params(("grant_id"=Uuid, Path)), request_body = StatusReasonRequest, responses((status=200, body=AccessGrantSummary)))]
pub async fn revoke_admin_access_grant(
    State(state): State<AppState>,
    AdminUser(user): AdminUser,
    headers: HeaderMap,
    Path(grant_id): Path<Uuid>,
    Json(req): Json<StatusReasonRequest>,
) -> Result<Json<AccessGrantSummary>, ApiError> {
    let request_id = request_id_from_headers(&headers);
    let correlation_id = correlation_id_from_headers(&headers);
    require_permission_with_request(
        &state,
        &user,
        "admin:access_grant:revoke",
        ResourceKind::Admin,
        None,
        request_id.clone(),
        correlation_id.clone(),
        None,
        None,
    )
    .await?;
    let out = license_service(&state)?
        .revoke_access_grant(
            user.user_id,
            grant_id,
            req.reason,
            request_id,
            correlation_id,
        )
        .await
        .map_err(map_license_error)?;
    Ok(Json(out))
}
