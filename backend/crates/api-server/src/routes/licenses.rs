use app_license::{
    AccessCheckInput, AccessCheckResult, AccessGrantSummary, ApiAccessKeySummary,
    ApiCallAccessLogSummary, ApiEndpointSpecSummary, ApiProviderConnectionSummary, AppLicenseError,
    CreateApiAccessKeyResponse, CreateApiEndpointSpecInput, CreateApiProviderConnectionInput,
    CreateTokenResponse, DownloadAccessLogSummary, DownloadEntitlementSummary,
    DownloadTokenIssueResponse, GatewayInvokeInput, LicenseEventSummary, LicenseSummary,
    LicenseTokenSummary, UsageEventSummary,
};
use axum::{
    Json, Router,
    body::Body,
    extract::{Path, Query, State},
    http::{HeaderMap, HeaderName, HeaderValue, StatusCode, header},
    response::Response,
    routing::{delete, get, post},
};
use domain_authz::ResourceKind;
use domain_license::LicenseTokenType;
use serde_json::{Map, Value, json};
use time::OffsetDateTime;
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

#[derive(Debug, serde::Deserialize, ToSchema)]
pub struct DownloadLogListQuery {
    pub page: Option<i64>,
    pub page_size: Option<i64>,
}

#[derive(Debug, serde::Deserialize, ToSchema)]
pub struct SellerProviderListQuery {
    pub asset_id: Option<Uuid>,
}

#[derive(Debug, serde::Deserialize, ToSchema)]
pub struct AdminDownloadLogListQuery {
    pub page: Option<i64>,
    pub page_size: Option<i64>,
    pub grant_id: Option<Uuid>,
    pub buyer_id: Option<Uuid>,
    pub seller_id: Option<Uuid>,
    pub status: Option<String>,
}

#[derive(Debug, serde::Deserialize, ToSchema)]
pub struct AdminApiCallLogListQuery {
    pub page: Option<i64>,
    pub page_size: Option<i64>,
    pub grant_id: Option<Uuid>,
    pub endpoint_id: Option<Uuid>,
    pub buyer_id: Option<Uuid>,
    pub seller_id: Option<Uuid>,
    pub status: Option<String>,
}

#[derive(Debug, serde::Deserialize, ToSchema)]
pub struct AdminUsageEventListQuery {
    pub page: Option<i64>,
    pub page_size: Option<i64>,
    pub grant_id: Option<Uuid>,
    pub buyer_id: Option<Uuid>,
    pub seller_id: Option<Uuid>,
    pub asset_id: Option<Uuid>,
    pub event_type: Option<String>,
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

#[derive(Debug, serde::Deserialize, serde::Serialize, ToSchema)]
pub struct CreateApiAccessKeyRequest {
    pub name: String,
    pub expires_at: Option<OffsetDateTime>,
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
        .route("/me/licenses", get(list_me_licenses))
        .route("/me/download-logs", get(list_me_download_logs))
        .route("/me/access-grants", get(list_me_access_grants))
        .route("/me/access-grants/{grant_id}", get(get_me_access_grant))
        .route("/access/check", post(check_access))
        .route(
            "/access/grants/{grant_id}/downloads",
            get(list_grant_download_entitlements),
        )
        .route(
            "/access/grants/{grant_id}/downloads/{entitlement_id}/tokens",
            post(create_download_token),
        )
        .route(
            "/access/grants/{grant_id}/api-keys",
            get(list_grant_api_keys).post(create_grant_api_key),
        )
        .route(
            "/access/grants/{grant_id}/api-keys/{key_id}",
            delete(revoke_grant_api_key),
        )
        .route(
            "/delivery/downloads/{download_token}",
            get(delivery_download),
        )
        .route(
            "/gateway/apis/{endpoint_key}",
            get(gateway_get).post(gateway_post),
        )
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
        .route(
            "/access/providers",
            get(list_seller_provider_connections).post(create_seller_provider_connection),
        )
        .route(
            "/access/providers/{provider_id}/endpoints",
            get(list_seller_endpoint_specs).post(create_seller_endpoint_spec),
        )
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
        .route("/delivery/download-logs", get(list_admin_download_logs))
        .route("/gateway/api-call-logs", get(list_admin_api_call_logs))
        .route("/usage/events", get(list_admin_usage_events))
        .with_state(state)
}

fn extract_request_ip(headers: &HeaderMap) -> Option<String> {
    headers
        .get("x-forwarded-for")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(',').next())
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(ToOwned::to_owned)
        .or_else(|| {
            headers
                .get("x-real-ip")
                .and_then(|v| v.to_str().ok())
                .map(str::trim)
                .filter(|v| !v.is_empty())
                .map(ToOwned::to_owned)
        })
}

fn api_key_from_headers(headers: &HeaderMap) -> Option<String> {
    if let Some(v) = headers.get("x-api-key").and_then(|v| v.to_str().ok()) {
        let key = v.trim();
        if !key.is_empty() {
            return Some(key.to_string());
        }
    }
    if let Some(v) = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
    {
        let value = v.trim();
        if let Some(rest) = value.strip_prefix("Bearer ") {
            let key = rest.trim();
            if !key.is_empty() {
                return Some(key.to_string());
            }
        }
    }
    None
}

fn idempotency_key_from_headers(headers: &HeaderMap) -> Option<String> {
    headers
        .get("Idempotency-Key")
        .or_else(|| headers.get("idempotency-key"))
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(ToOwned::to_owned)
}

fn passthrough_request_headers(headers: &HeaderMap) -> Vec<(String, String)> {
    headers
        .iter()
        .filter_map(|(k, v)| {
            v.to_str()
                .ok()
                .map(|vv| (k.as_str().to_string(), vv.to_string()))
        })
        .collect()
}

#[utoipa::path(get, path = "/api/v1/me/licenses", tag = "licenses", security(("bearerAuth" = [])), responses((status=200, body=[LicenseSummary])))]
pub async fn list_me_licenses(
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

#[utoipa::path(get, path = "/api/v1/me/download-logs", tag = "downloads", security(("bearerAuth" = [])), params(("page"=Option<i64>, Query), ("page_size"=Option<i64>, Query)), responses((status=200, body=[DownloadAccessLogSummary])))]
pub async fn list_me_download_logs(
    State(state): State<AppState>,
    BuyerUser(user): BuyerUser,
    Query(q): Query<DownloadLogListQuery>,
) -> Result<Json<Vec<DownloadAccessLogSummary>>, ApiError> {
    require_permission(
        &state,
        &user,
        "access_grant:read_own",
        ResourceKind::AccessGrant,
        None,
    )
    .await?;
    let out = license_service(&state)?
        .list_download_access_logs_for_buyer(
            user.user_id,
            q.page.unwrap_or(1),
            q.page_size.unwrap_or(20),
        )
        .await
        .map_err(map_license_error)?;
    Ok(Json(out))
}

#[utoipa::path(get, path = "/api/v1/me/access-grants", tag = "access-grants", security(("bearerAuth" = [])), responses((status=200, body=[AccessGrantSummary])))]
pub async fn list_me_access_grants(
    State(state): State<AppState>,
    BuyerUser(user): BuyerUser,
    Query(q): Query<AccessGrantListQuery>,
) -> Result<Json<Vec<AccessGrantSummary>>, ApiError> {
    require_permission(
        &state,
        &user,
        "access_grant:read_own",
        ResourceKind::AccessGrant,
        None,
    )
    .await?;
    let out = license_service(&state)?
        .list_access_grants_for_buyer_all(
            user.user_id,
            q.status,
            q.page.unwrap_or(1),
            q.page_size.unwrap_or(20),
        )
        .await
        .map_err(map_license_error)?;
    Ok(Json(out))
}

#[utoipa::path(get, path = "/api/v1/me/access-grants/{grant_id}", tag = "access-grants", security(("bearerAuth" = [])), params(("grant_id"=Uuid, Path)), responses((status=200, body=AccessGrantSummary)))]
pub async fn get_me_access_grant(
    State(state): State<AppState>,
    BuyerUser(user): BuyerUser,
    Path(grant_id): Path<Uuid>,
) -> Result<Json<AccessGrantSummary>, ApiError> {
    require_permission(
        &state,
        &user,
        "access_grant:read_own",
        ResourceKind::AccessGrant,
        Some(grant_id),
    )
    .await?;
    let out = license_service(&state)?
        .get_access_grant_for_buyer(user.user_id, grant_id)
        .await
        .map_err(map_license_error)?;
    Ok(Json(out))
}

#[utoipa::path(post, path = "/api/v1/access/check", tag = "access-grants", security(("bearerAuth" = [])), request_body = AccessCheckInput, responses((status=200, body=AccessCheckResult)))]
pub async fn check_access(
    State(state): State<AppState>,
    BuyerUser(user): BuyerUser,
    headers: HeaderMap,
    Json(mut req): Json<AccessCheckInput>,
) -> Result<Json<AccessCheckResult>, ApiError> {
    require_permission(
        &state,
        &user,
        "access_grant:check_own",
        ResourceKind::AccessGrant,
        Some(req.grant_id),
    )
    .await?;
    if req.request_ip.is_none() {
        req.request_ip = extract_request_ip(&headers);
    }
    let out = license_service(&state)?
        .check_access(user.user_id, req)
        .await
        .map_err(map_license_error)?;
    Ok(Json(out))
}

#[utoipa::path(get, path = "/api/v1/access/grants/{grant_id}/downloads", tag = "downloads", security(("bearerAuth" = [])), params(("grant_id"=Uuid, Path)), responses((status=200, body=[DownloadEntitlementSummary])))]
pub async fn list_grant_download_entitlements(
    State(state): State<AppState>,
    BuyerUser(user): BuyerUser,
    Path(grant_id): Path<Uuid>,
) -> Result<Json<Vec<DownloadEntitlementSummary>>, ApiError> {
    require_permission(
        &state,
        &user,
        "access_grant:read_own",
        ResourceKind::AccessGrant,
        Some(grant_id),
    )
    .await?;
    let out = license_service(&state)?
        .list_download_entitlements_for_grant(user.user_id, grant_id)
        .await
        .map_err(map_license_error)?;
    Ok(Json(out))
}

#[utoipa::path(post, path = "/api/v1/access/grants/{grant_id}/downloads/{entitlement_id}/tokens", tag = "downloads", security(("bearerAuth" = [])), params(("grant_id"=Uuid, Path), ("entitlement_id"=Uuid, Path)), responses((status=200, body=DownloadTokenIssueResponse)))]
pub async fn create_download_token(
    State(state): State<AppState>,
    BuyerUser(user): BuyerUser,
    headers: HeaderMap,
    Path((grant_id, entitlement_id)): Path<(Uuid, Uuid)>,
) -> Result<Json<DownloadTokenIssueResponse>, ApiError> {
    require_permission(
        &state,
        &user,
        "download_token:create_own",
        ResourceKind::AccessGrant,
        Some(grant_id),
    )
    .await?;
    let out = license_service(&state)?
        .issue_download_token(
            user.user_id,
            grant_id,
            entitlement_id,
            extract_request_ip(&headers),
            headers
                .get(header::USER_AGENT)
                .and_then(|v| v.to_str().ok())
                .map(ToOwned::to_owned),
            idempotency_key_from_headers(&headers),
        )
        .await
        .map_err(map_license_error)?;
    Ok(Json(out))
}

#[utoipa::path(get, path = "/api/v1/access/grants/{grant_id}/api-keys", tag = "api-keys", security(("bearerAuth" = [])), params(("grant_id"=Uuid, Path)), responses((status=200, body=[ApiAccessKeySummary])))]
pub async fn list_grant_api_keys(
    State(state): State<AppState>,
    BuyerUser(user): BuyerUser,
    Path(grant_id): Path<Uuid>,
) -> Result<Json<Vec<ApiAccessKeySummary>>, ApiError> {
    require_permission(
        &state,
        &user,
        "access_grant:read_own",
        ResourceKind::AccessGrant,
        Some(grant_id),
    )
    .await?;
    let out = license_service(&state)?
        .list_api_access_keys_for_grant(user.user_id, grant_id)
        .await
        .map_err(map_license_error)?;
    Ok(Json(out))
}

#[utoipa::path(post, path = "/api/v1/access/grants/{grant_id}/api-keys", tag = "api-keys", security(("bearerAuth" = [])), params(("grant_id"=Uuid, Path)), request_body = CreateApiAccessKeyRequest, responses((status=200, body=CreateApiAccessKeyResponse)))]
pub async fn create_grant_api_key(
    State(state): State<AppState>,
    BuyerUser(user): BuyerUser,
    Path(grant_id): Path<Uuid>,
    Json(req): Json<CreateApiAccessKeyRequest>,
) -> Result<Json<CreateApiAccessKeyResponse>, ApiError> {
    require_permission(
        &state,
        &user,
        "api_key:create_own",
        ResourceKind::AccessGrant,
        Some(grant_id),
    )
    .await?;
    let out = license_service(&state)?
        .create_api_access_key(user.user_id, grant_id, req.name, req.expires_at)
        .await
        .map_err(map_license_error)?;
    Ok(Json(out))
}

#[utoipa::path(delete, path = "/api/v1/access/grants/{grant_id}/api-keys/{key_id}", tag = "api-keys", security(("bearerAuth" = [])), params(("grant_id"=Uuid, Path), ("key_id"=Uuid, Path)), responses((status=204)))]
pub async fn revoke_grant_api_key(
    State(state): State<AppState>,
    BuyerUser(user): BuyerUser,
    Path((grant_id, key_id)): Path<(Uuid, Uuid)>,
) -> Result<StatusCode, ApiError> {
    require_permission(
        &state,
        &user,
        "api_key:revoke_own",
        ResourceKind::AccessGrant,
        Some(grant_id),
    )
    .await?;
    license_service(&state)?
        .revoke_api_access_key(user.user_id, grant_id, key_id)
        .await
        .map_err(map_license_error)?;
    Ok(StatusCode::NO_CONTENT)
}

#[utoipa::path(get, path = "/api/v1/delivery/downloads/{download_token}", tag = "downloads", params(("download_token"=String, Path)), responses((status=200, description="Binary file stream")))]
pub async fn delivery_download(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(download_token): Path<String>,
) -> Result<Response, ApiError> {
    let request_id =
        request_id_from_headers(&headers).unwrap_or_else(|| Uuid::now_v7().to_string());
    let out = license_service(&state)?
        .consume_download_token(
            &download_token,
            request_id.clone(),
            extract_request_ip(&headers),
            headers
                .get(header::USER_AGENT)
                .and_then(|v| v.to_str().ok())
                .map(ToOwned::to_owned),
            headers
                .get(header::RANGE)
                .and_then(|v| v.to_str().ok())
                .map(ToOwned::to_owned),
        )
        .await
        .map_err(map_license_error)?;
    let mut resp = Response::new(Body::from(out.bytes));
    *resp.status_mut() = StatusCode::from_u16(out.status_code).unwrap_or(StatusCode::OK);
    if let Ok(v) = HeaderValue::from_str(&out.content_type) {
        resp.headers_mut().insert(header::CONTENT_TYPE, v);
    }
    if let Some(content_range) = out.content_range
        && let Ok(v) = HeaderValue::from_str(&content_range)
    {
        resp.headers_mut().insert(header::CONTENT_RANGE, v);
    }
    resp.headers_mut()
        .insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));
    let mut filename = out.filename.replace('"', "");
    if filename.is_empty() {
        filename = "download.bin".to_string();
    }
    if let Ok(v) = HeaderValue::from_str(&format!("attachment; filename=\"{filename}\"")) {
        resp.headers_mut().insert(header::CONTENT_DISPOSITION, v);
    }
    if let Ok(v) = HeaderValue::from_str(&out.request_id) {
        resp.headers_mut()
            .insert(HeaderName::from_static("x-request-id"), v);
    }
    Ok(resp)
}

#[utoipa::path(get, path = "/api/v1/gateway/apis/{endpoint_key}", tag = "gateway", params(("endpoint_key"=String, Path)), responses((status=200, body=Value)))]
pub async fn gateway_get(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(endpoint_key): Path<String>,
    Query(query): Query<std::collections::HashMap<String, String>>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let raw_api_key =
        api_key_from_headers(&headers).ok_or_else(|| ApiError::unauthorized("missing api key"))?;
    let mut query_map = Map::new();
    for (k, v) in query {
        query_map.insert(k, Value::String(v));
    }
    let out = license_service(&state)?
        .invoke_gateway(
            &raw_api_key,
            GatewayInvokeInput {
                endpoint_key,
                method: "GET".to_string(),
                query: Value::Object(query_map),
                body: json!({}),
                request_headers: passthrough_request_headers(&headers),
                request_ip: extract_request_ip(&headers),
                user_agent: headers
                    .get(header::USER_AGENT)
                    .and_then(|v| v.to_str().ok())
                    .map(ToOwned::to_owned),
                request_id: request_id_from_headers(&headers),
                idempotency_key: idempotency_key_from_headers(&headers),
            },
        )
        .await
        .map_err(map_license_error)?;
    let status = StatusCode::from_u16(out.status_code).unwrap_or(StatusCode::OK);
    Ok((status, Json(out.body)))
}

#[utoipa::path(post, path = "/api/v1/gateway/apis/{endpoint_key}", tag = "gateway", params(("endpoint_key"=String, Path)), request_body = Value, responses((status=200, body=Value)))]
pub async fn gateway_post(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(endpoint_key): Path<String>,
    Json(body): Json<Value>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let raw_api_key =
        api_key_from_headers(&headers).ok_or_else(|| ApiError::unauthorized("missing api key"))?;
    let out = license_service(&state)?
        .invoke_gateway(
            &raw_api_key,
            GatewayInvokeInput {
                endpoint_key,
                method: "POST".to_string(),
                query: json!({}),
                body,
                request_headers: passthrough_request_headers(&headers),
                request_ip: extract_request_ip(&headers),
                user_agent: headers
                    .get(header::USER_AGENT)
                    .and_then(|v| v.to_str().ok())
                    .map(ToOwned::to_owned),
                request_id: request_id_from_headers(&headers),
                idempotency_key: idempotency_key_from_headers(&headers),
            },
        )
        .await
        .map_err(map_license_error)?;
    let status = StatusCode::from_u16(out.status_code).unwrap_or(StatusCode::OK);
    Ok((status, Json(out.body)))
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

#[utoipa::path(
    post,
    path = "/api/v1/seller/access/providers",
    tag = "seller-licenses",
    security(("bearerAuth" = [])),
    request_body = CreateApiProviderConnectionInput,
    responses((status=200, body=ApiProviderConnectionSummary))
)]
pub async fn create_seller_provider_connection(
    State(state): State<AppState>,
    SellerUser(user): SellerUser,
    Json(req): Json<CreateApiProviderConnectionInput>,
) -> Result<Json<ApiProviderConnectionSummary>, ApiError> {
    require_permission(
        &state,
        &user,
        "asset:update_own",
        ResourceKind::Asset,
        Some(req.asset_id),
    )
    .await?;
    let out = license_service(&state)?
        .create_api_provider_connection_for_seller(user.user_id, req)
        .await
        .map_err(map_license_error)?;
    Ok(Json(out))
}

#[utoipa::path(
    get,
    path = "/api/v1/seller/access/providers",
    tag = "seller-licenses",
    security(("bearerAuth" = [])),
    params(("asset_id"=Option<Uuid>, Query)),
    responses((status=200, body=[ApiProviderConnectionSummary]))
)]
pub async fn list_seller_provider_connections(
    State(state): State<AppState>,
    SellerUser(user): SellerUser,
    Query(q): Query<SellerProviderListQuery>,
) -> Result<Json<Vec<ApiProviderConnectionSummary>>, ApiError> {
    require_permission(
        &state,
        &user,
        "seller:license:read_related",
        ResourceKind::License,
        None,
    )
    .await?;
    let out = license_service(&state)?
        .list_api_provider_connections_for_seller(user.user_id, q.asset_id)
        .await
        .map_err(map_license_error)?;
    Ok(Json(out))
}

#[utoipa::path(
    post,
    path = "/api/v1/seller/access/providers/{provider_id}/endpoints",
    tag = "seller-licenses",
    security(("bearerAuth" = [])),
    params(("provider_id"=Uuid, Path)),
    request_body = CreateApiEndpointSpecInput,
    responses((status=200, body=ApiEndpointSpecSummary))
)]
pub async fn create_seller_endpoint_spec(
    State(state): State<AppState>,
    SellerUser(user): SellerUser,
    Path(provider_id): Path<Uuid>,
    Json(req): Json<CreateApiEndpointSpecInput>,
) -> Result<Json<ApiEndpointSpecSummary>, ApiError> {
    require_permission(
        &state,
        &user,
        "seller:license:read_related",
        ResourceKind::License,
        None,
    )
    .await?;
    let out = license_service(&state)?
        .create_api_endpoint_spec_for_seller(user.user_id, provider_id, req)
        .await
        .map_err(map_license_error)?;
    Ok(Json(out))
}

#[utoipa::path(
    get,
    path = "/api/v1/seller/access/providers/{provider_id}/endpoints",
    tag = "seller-licenses",
    security(("bearerAuth" = [])),
    params(("provider_id"=Uuid, Path)),
    responses((status=200, body=[ApiEndpointSpecSummary]))
)]
pub async fn list_seller_endpoint_specs(
    State(state): State<AppState>,
    SellerUser(user): SellerUser,
    Path(provider_id): Path<Uuid>,
) -> Result<Json<Vec<ApiEndpointSpecSummary>>, ApiError> {
    require_permission(
        &state,
        &user,
        "seller:license:read_related",
        ResourceKind::License,
        None,
    )
    .await?;
    let out = license_service(&state)?
        .list_api_endpoint_specs_for_seller(user.user_id, provider_id)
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

#[utoipa::path(
    get,
    path = "/api/v1/admin/delivery/download-logs",
    tag = "admin-access-grants",
    security(("bearerAuth" = [])),
    params(
        ("page"=Option<i64>, Query),
        ("page_size"=Option<i64>, Query),
        ("grant_id"=Option<Uuid>, Query),
        ("buyer_id"=Option<Uuid>, Query),
        ("seller_id"=Option<Uuid>, Query),
        ("status"=Option<String>, Query)
    ),
    responses((status=200, body=[DownloadAccessLogSummary]))
)]
pub async fn list_admin_download_logs(
    State(state): State<AppState>,
    AdminUser(user): AdminUser,
    Query(q): Query<AdminDownloadLogListQuery>,
) -> Result<Json<Vec<DownloadAccessLogSummary>>, ApiError> {
    require_permission(
        &state,
        &user,
        "admin:access_grant:list",
        ResourceKind::Admin,
        None,
    )
    .await?;
    let out = license_service(&state)?
        .list_download_access_logs_admin(
            q.page.unwrap_or(1),
            q.page_size.unwrap_or(50),
            q.grant_id,
            q.buyer_id,
            q.seller_id,
            q.status,
        )
        .await
        .map_err(map_license_error)?;
    Ok(Json(out))
}

#[utoipa::path(
    get,
    path = "/api/v1/admin/gateway/api-call-logs",
    tag = "admin-access-grants",
    security(("bearerAuth" = [])),
    params(
        ("page"=Option<i64>, Query),
        ("page_size"=Option<i64>, Query),
        ("grant_id"=Option<Uuid>, Query),
        ("endpoint_id"=Option<Uuid>, Query),
        ("buyer_id"=Option<Uuid>, Query),
        ("seller_id"=Option<Uuid>, Query),
        ("status"=Option<String>, Query)
    ),
    responses((status=200, body=[ApiCallAccessLogSummary]))
)]
pub async fn list_admin_api_call_logs(
    State(state): State<AppState>,
    AdminUser(user): AdminUser,
    Query(q): Query<AdminApiCallLogListQuery>,
) -> Result<Json<Vec<ApiCallAccessLogSummary>>, ApiError> {
    require_permission(
        &state,
        &user,
        "admin:access_grant:list",
        ResourceKind::Admin,
        None,
    )
    .await?;
    let out = license_service(&state)?
        .list_api_call_access_logs_admin(
            q.page.unwrap_or(1),
            q.page_size.unwrap_or(50),
            q.grant_id,
            q.endpoint_id,
            q.buyer_id,
            q.seller_id,
            q.status,
        )
        .await
        .map_err(map_license_error)?;
    Ok(Json(out))
}

#[utoipa::path(
    get,
    path = "/api/v1/admin/usage/events",
    tag = "admin-access-grants",
    security(("bearerAuth" = [])),
    params(
        ("page"=Option<i64>, Query),
        ("page_size"=Option<i64>, Query),
        ("grant_id"=Option<Uuid>, Query),
        ("buyer_id"=Option<Uuid>, Query),
        ("seller_id"=Option<Uuid>, Query),
        ("asset_id"=Option<Uuid>, Query),
        ("event_type"=Option<String>, Query)
    ),
    responses((status=200, body=[UsageEventSummary]))
)]
pub async fn list_admin_usage_events(
    State(state): State<AppState>,
    AdminUser(user): AdminUser,
    Query(q): Query<AdminUsageEventListQuery>,
) -> Result<Json<Vec<UsageEventSummary>>, ApiError> {
    require_permission(
        &state,
        &user,
        "admin:access_grant:list",
        ResourceKind::Admin,
        None,
    )
    .await?;
    let out = license_service(&state)?
        .list_usage_events_admin(
            q.page.unwrap_or(1),
            q.page_size.unwrap_or(50),
            q.grant_id,
            q.buyer_id,
            q.seller_id,
            q.asset_id,
            q.event_type,
        )
        .await
        .map_err(map_license_error)?;
    Ok(Json(out))
}
