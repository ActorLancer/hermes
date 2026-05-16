use std::{
    collections::hash_map::DefaultHasher,
    hash::{Hash, Hasher},
    time::Duration,
};

use app_assets::{
    AppAssetError, AssetSummary, AssetVersionSummary, CreateAssetRequest,
    CreateAssetVersionRequest, CreateUploadUrlRequest, IngestionJobSummary, PublicAssetSummary,
    QualityProfileSummary, RejectReviewRequest, RequestChangesReviewRequest, TableSummary,
    UpdateAssetRequest,
};
use app_authz::AuthorizationService;
use axum::{
    Json, Router,
    extract::{Path, Query, State},
    http::HeaderMap,
    routing::{get, post},
};
use domain_authz::{Actor, AuthzError, AuthzRequest, ResourceKind, ResourceRef, RoleCode};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::{
    error::ApiError,
    extractors::current_user::{AdminUser, SellerUser},
    state::AppState,
};

pub fn seller_assets_router(state: AppState) -> Router<AppState> {
    Router::new()
        .route("/assets", post(create_asset).get(list_assets))
        .route("/assets/{asset_id}", get(get_asset).patch(update_asset))
        .route(
            "/assets/{asset_id}/versions",
            post(create_version).get(list_versions),
        )
        .route("/assets/{asset_id}/versions/{version_id}", get(get_version))
        .route(
            "/assets/{asset_id}/versions/{version_id}/files/upload-url",
            post(create_upload_url),
        )
        .route(
            "/assets/{asset_id}/versions/{version_id}/files/{file_id}/complete",
            post(complete_upload),
        )
        .route(
            "/assets/{asset_id}/versions/{version_id}/files",
            get(list_files),
        )
        .route(
            "/assets/{asset_id}/versions/{version_id}/ingestion-jobs",
            get(list_ingestion_jobs),
        )
        .route(
            "/assets/{asset_id}/versions/{version_id}/tables",
            get(list_tables),
        )
        .route(
            "/assets/{asset_id}/versions/{version_id}/tables/{table_id}",
            get(get_table),
        )
        .route(
            "/assets/{asset_id}/versions/{version_id}/quality-profile",
            get(get_quality_profile),
        )
        .route(
            "/assets/{asset_id}/versions/{version_id}/submit-review",
            post(submit_review),
        )
        .with_state(state)
}

pub fn admin_assets_router(state: AppState) -> Router<AppState> {
    Router::new()
        .route("/assets/review-queue", get(review_queue))
        .route(
            "/assets/{asset_id}/versions/{version_id}/review",
            get(get_review),
        )
        .route(
            "/assets/{asset_id}/versions/{version_id}/approve",
            post(approve_review),
        )
        .route(
            "/assets/{asset_id}/versions/{version_id}/reject",
            post(reject_review),
        )
        .route(
            "/assets/{asset_id}/versions/{version_id}/request-changes",
            post(request_changes_review),
        )
        .route("/assets/{asset_id}/suspend", post(suspend_asset))
        .with_state(state)
}

pub fn public_assets_router(state: AppState) -> Router<AppState> {
    Router::new()
        .route("/assets", get(list_public_assets))
        .route("/assets/{slug}", get(get_public_asset))
        .route(
            "/assets/{slug}/quality-summary",
            get(get_public_quality_summary),
        )
        .route(
            "/assets/{slug}/schema-summary",
            get(get_public_schema_summary),
        )
        .with_state(state)
}

#[derive(Debug, ToSchema, serde::Deserialize)]
pub struct CompleteUploadRequestDto {
    pub etag: Option<String>,
    pub sha256: Option<String>,
    pub blake3: Option<String>,
}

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

fn review_summary_cache_key(asset_id: Uuid) -> String {
    format!("review:asset:{asset_id}:summary")
}

fn review_queue_cache_key(status: &str, page: i64, page_size: i64, filter: &str) -> String {
    let mut hasher = DefaultHasher::new();
    filter.hash(&mut hasher);
    let filter_hash = format!("{:x}", hasher.finish());
    format!("review:queue:{status}:page:{page}:size:{page_size}:filter:{filter_hash}")
}

fn request_id_from_headers(headers: &HeaderMap) -> Option<String> {
    headers
        .get("x-request-id")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(ToOwned::to_owned)
}

fn correlation_id_from_headers(headers: &HeaderMap) -> Option<String> {
    headers
        .get("x-correlation-id")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(ToOwned::to_owned)
        .or_else(|| request_id_from_headers(headers))
}

async fn invalidate_review_queue_caches(state: &AppState) -> Result<(), ApiError> {
    if let Some(redis) = &state.redis {
        let _ = redis
            .cleanup_runtime_keys(&["review:queue:*"])
            .await
            .map_err(|_| ApiError::InternalServerError)?;
    }
    Ok(())
}

fn asset_service(state: &AppState) -> Result<&app_assets::AssetService, ApiError> {
    state
        .asset_service
        .as_deref()
        .ok_or(ApiError::InternalServerError)
}

fn to_actor(user: &app_auth::CurrentUser) -> Actor {
    Actor {
        user_id: user.user_id,
        roles: vec![match user.role {
            domain_user::UserRole::Buyer => RoleCode::Buyer,
            domain_user::UserRole::Seller => RoleCode::Seller,
            domain_user::UserRole::Admin => RoleCode::Admin,
        }],
        is_active: user.status == "active",
        is_email_verified: user.email_verified,
    }
}

fn map_authz_error(err: AuthzError) -> ApiError {
    match err {
        AuthzError::Unauthorized => ApiError::unauthorized("authentication required"),
        AuthzError::Forbidden(reason) => {
            ApiError::forbidden("forbidden").with_details(serde_json::json!({
                "reason": reason,
            }))
        }
        AuthzError::UnknownPermission(reason) => ApiError::bad_request(reason),
        AuthzError::ResourceNotFoundOrHidden => ApiError::not_found("not found"),
        AuthzError::RepositoryError(_) | AuthzError::CacheError(_) => ApiError::InternalServerError,
    }
}

pub(crate) async fn require_permission(
    state: &AppState,
    user: &app_auth::CurrentUser,
    action: &str,
    kind: ResourceKind,
    id: Option<Uuid>,
) -> Result<(), ApiError> {
    require_permission_with_request(state, user, action, kind, id, None).await
}

pub(crate) async fn require_permission_with_request(
    state: &AppState,
    user: &app_auth::CurrentUser,
    action: &str,
    kind: ResourceKind,
    id: Option<Uuid>,
    request_id: Option<String>,
) -> Result<(), ApiError> {
    state
        .authz_service
        .require(AuthzRequest {
            actor: Some(to_actor(user)),
            action: action.to_string(),
            resource: ResourceRef { kind, id },
            context: None,
            request_id,
        })
        .await
        .map_err(map_authz_error)
}

#[utoipa::path(post, path = "/api/v1/seller/assets", tag = "assets", security(("bearerAuth" = [])), request_body = CreateAssetRequest, responses((status = 200, body = AssetSummary)))]
pub async fn create_asset(
    State(state): State<AppState>,
    SellerUser(user): SellerUser,
    Json(req): Json<CreateAssetRequest>,
) -> Result<Json<AssetSummary>, ApiError> {
    require_permission(&state, &user, "asset:create", ResourceKind::Asset, None).await?;
    let svc = asset_service(&state)?;
    let out = svc
        .create_asset(user.user_id, req)
        .await
        .map_err(map_asset_error)?;
    Ok(Json(out))
}

#[utoipa::path(get, path = "/api/v1/seller/assets", tag = "assets", security(("bearerAuth" = [])), responses((status = 200, body = [AssetSummary])))]
pub async fn list_assets(
    State(state): State<AppState>,
    SellerUser(user): SellerUser,
) -> Result<Json<Vec<AssetSummary>>, ApiError> {
    require_permission(&state, &user, "asset:read_own", ResourceKind::Asset, None).await?;
    let svc = asset_service(&state)?;
    let out = svc
        .list_assets(user.user_id)
        .await
        .map_err(map_asset_error)?;
    Ok(Json(out))
}

#[utoipa::path(get, path = "/api/v1/seller/assets/{asset_id}", tag = "assets", security(("bearerAuth" = [])), params(("asset_id" = Uuid, Path)), responses((status = 200, body = AssetSummary)))]
pub async fn get_asset(
    State(state): State<AppState>,
    SellerUser(user): SellerUser,
    Path(asset_id): Path<Uuid>,
) -> Result<Json<AssetSummary>, ApiError> {
    require_permission(
        &state,
        &user,
        "asset:read_own",
        ResourceKind::Asset,
        Some(asset_id),
    )
    .await?;
    let svc = asset_service(&state)?;
    let out = svc
        .get_asset(user.user_id, asset_id)
        .await
        .map_err(map_asset_error)?;
    Ok(Json(out))
}

#[utoipa::path(patch, path = "/api/v1/seller/assets/{asset_id}", tag = "assets", security(("bearerAuth" = [])), params(("asset_id" = Uuid, Path)), request_body = UpdateAssetRequest, responses((status = 200, body = AssetSummary)))]
pub async fn update_asset(
    State(state): State<AppState>,
    SellerUser(user): SellerUser,
    Path(asset_id): Path<Uuid>,
    Json(req): Json<UpdateAssetRequest>,
) -> Result<Json<AssetSummary>, ApiError> {
    require_permission(
        &state,
        &user,
        "asset:update_own",
        ResourceKind::Asset,
        Some(asset_id),
    )
    .await?;
    let svc = asset_service(&state)?;
    let out = svc
        .update_asset(user.user_id, asset_id, req)
        .await
        .map_err(map_asset_error)?;
    Ok(Json(out))
}

#[utoipa::path(post, path = "/api/v1/seller/assets/{asset_id}/versions", tag = "assets", security(("bearerAuth" = [])), params(("asset_id" = Uuid, Path)), request_body = CreateAssetVersionRequest, responses((status = 200, body = AssetVersionSummary)))]
pub async fn create_version(
    State(state): State<AppState>,
    SellerUser(user): SellerUser,
    Path(asset_id): Path<Uuid>,
    Json(req): Json<CreateAssetVersionRequest>,
) -> Result<Json<AssetVersionSummary>, ApiError> {
    require_permission(
        &state,
        &user,
        "asset:update_own",
        ResourceKind::Asset,
        Some(asset_id),
    )
    .await?;
    let svc = asset_service(&state)?;
    Ok(Json(
        svc.create_version(user.user_id, asset_id, req)
            .await
            .map_err(map_asset_error)?,
    ))
}

#[utoipa::path(get, path = "/api/v1/seller/assets/{asset_id}/versions", tag = "assets", security(("bearerAuth" = [])), params(("asset_id" = Uuid, Path)), responses((status = 200, body = [AssetVersionSummary])))]
pub async fn list_versions(
    State(state): State<AppState>,
    SellerUser(user): SellerUser,
    Path(asset_id): Path<Uuid>,
) -> Result<Json<Vec<AssetVersionSummary>>, ApiError> {
    require_permission(
        &state,
        &user,
        "asset:read_own",
        ResourceKind::Asset,
        Some(asset_id),
    )
    .await?;
    let svc = asset_service(&state)?;
    Ok(Json(
        svc.list_versions(user.user_id, asset_id)
            .await
            .map_err(map_asset_error)?,
    ))
}

#[utoipa::path(get, path = "/api/v1/seller/assets/{asset_id}/versions/{version_id}", tag = "assets", security(("bearerAuth" = [])), params(("asset_id" = Uuid, Path), ("version_id" = Uuid, Path)), responses((status = 200, body = AssetVersionSummary)))]
pub async fn get_version(
    State(state): State<AppState>,
    SellerUser(user): SellerUser,
    Path((asset_id, version_id)): Path<(Uuid, Uuid)>,
) -> Result<Json<AssetVersionSummary>, ApiError> {
    require_permission(
        &state,
        &user,
        "asset:read_own",
        ResourceKind::Asset,
        Some(asset_id),
    )
    .await?;
    let svc = asset_service(&state)?;
    Ok(Json(
        svc.get_version(user.user_id, asset_id, version_id)
            .await
            .map_err(map_asset_error)?,
    ))
}

#[utoipa::path(post, path = "/api/v1/seller/assets/{asset_id}/versions/{version_id}/files/upload-url", tag = "assets", security(("bearerAuth" = [])), params(("asset_id" = Uuid, Path), ("version_id" = Uuid, Path)), request_body = CreateUploadUrlRequest, responses((status = 200, body = app_assets::UploadUrlResponse)))]
pub async fn create_upload_url(
    State(state): State<AppState>,
    SellerUser(user): SellerUser,
    Path((asset_id, version_id)): Path<(Uuid, Uuid)>,
    Json(req): Json<CreateUploadUrlRequest>,
) -> Result<Json<app_assets::UploadUrlResponse>, ApiError> {
    require_permission(
        &state,
        &user,
        "asset_file:upload_own",
        ResourceKind::Asset,
        Some(asset_id),
    )
    .await?;
    let svc = asset_service(&state)?;
    Ok(Json(
        svc.create_upload_url(user.user_id, asset_id, version_id, req)
            .await
            .map_err(map_asset_error)?,
    ))
}

#[utoipa::path(post, path = "/api/v1/seller/assets/{asset_id}/versions/{version_id}/files/{file_id}/complete", tag = "assets", security(("bearerAuth" = [])), params(("asset_id" = Uuid, Path), ("version_id" = Uuid, Path), ("file_id" = Uuid, Path)), request_body = CompleteUploadRequestDto, responses((status = 200, body = app_assets::AssetFileSummary)))]
pub async fn complete_upload(
    State(state): State<AppState>,
    SellerUser(user): SellerUser,
    Path((asset_id, version_id, file_id)): Path<(Uuid, Uuid, Uuid)>,
    Json(req): Json<CompleteUploadRequestDto>,
) -> Result<Json<app_assets::AssetFileSummary>, ApiError> {
    require_permission(
        &state,
        &user,
        "asset_file:upload_own",
        ResourceKind::Asset,
        Some(asset_id),
    )
    .await?;
    let svc = asset_service(&state)?;
    Ok(Json(
        svc.complete_upload(
            user.user_id,
            asset_id,
            version_id,
            file_id,
            app_assets::CompleteUploadRequest {
                etag: req.etag,
                sha256: req.sha256,
                blake3: req.blake3,
            },
        )
        .await
        .map_err(map_asset_error)?,
    ))
}

#[utoipa::path(get, path = "/api/v1/seller/assets/{asset_id}/versions/{version_id}/files", tag = "assets", security(("bearerAuth" = [])), params(("asset_id" = Uuid, Path), ("version_id" = Uuid, Path)), responses((status = 200, body = [app_assets::AssetFileSummary])))]
pub async fn list_files(
    State(state): State<AppState>,
    SellerUser(user): SellerUser,
    Path((asset_id, version_id)): Path<(Uuid, Uuid)>,
) -> Result<Json<Vec<app_assets::AssetFileSummary>>, ApiError> {
    require_permission(
        &state,
        &user,
        "asset_file:read_metadata_own",
        ResourceKind::Asset,
        Some(asset_id),
    )
    .await?;
    let svc = asset_service(&state)?;
    Ok(Json(
        svc.list_files(user.user_id, asset_id, version_id)
            .await
            .map_err(map_asset_error)?,
    ))
}

#[utoipa::path(get, path = "/api/v1/seller/assets/{asset_id}/versions/{version_id}/ingestion-jobs", tag = "assets", security(("bearerAuth" = [])), params(("asset_id" = Uuid, Path), ("version_id" = Uuid, Path)), responses((status = 200, body = [IngestionJobSummary])))]
pub async fn list_ingestion_jobs(
    State(state): State<AppState>,
    SellerUser(user): SellerUser,
    Path((asset_id, version_id)): Path<(Uuid, Uuid)>,
) -> Result<Json<Vec<IngestionJobSummary>>, ApiError> {
    require_permission(
        &state,
        &user,
        "asset_file:read_metadata_own",
        ResourceKind::Asset,
        Some(asset_id),
    )
    .await?;
    let svc = asset_service(&state)?;
    Ok(Json(
        svc.list_ingestion_jobs(user.user_id, asset_id, version_id)
            .await
            .map_err(map_asset_error)?,
    ))
}

#[utoipa::path(get, path = "/api/v1/seller/assets/{asset_id}/versions/{version_id}/tables", tag = "assets", security(("bearerAuth" = [])), params(("asset_id" = Uuid, Path), ("version_id" = Uuid, Path)), responses((status = 200, body = [TableSummary])))]
pub async fn list_tables(
    State(state): State<AppState>,
    SellerUser(user): SellerUser,
    Path((asset_id, version_id)): Path<(Uuid, Uuid)>,
) -> Result<Json<Vec<TableSummary>>, ApiError> {
    require_permission(
        &state,
        &user,
        "asset_file:read_metadata_own",
        ResourceKind::Asset,
        Some(asset_id),
    )
    .await?;
    let svc = asset_service(&state)?;
    Ok(Json(
        svc.list_tables(user.user_id, asset_id, version_id)
            .await
            .map_err(map_asset_error)?,
    ))
}

#[utoipa::path(get, path = "/api/v1/seller/assets/{asset_id}/versions/{version_id}/tables/{table_id}", tag = "assets", security(("bearerAuth" = [])), params(("asset_id" = Uuid, Path), ("version_id" = Uuid, Path), ("table_id" = Uuid, Path)), responses((status = 200, body = TableSummary)))]
pub async fn get_table(
    State(state): State<AppState>,
    SellerUser(user): SellerUser,
    Path((asset_id, version_id, table_id)): Path<(Uuid, Uuid, Uuid)>,
) -> Result<Json<TableSummary>, ApiError> {
    require_permission(
        &state,
        &user,
        "asset_file:read_metadata_own",
        ResourceKind::Asset,
        Some(asset_id),
    )
    .await?;
    let svc = asset_service(&state)?;
    Ok(Json(
        svc.get_table(user.user_id, asset_id, version_id, table_id)
            .await
            .map_err(map_asset_error)?,
    ))
}

#[utoipa::path(get, path = "/api/v1/seller/assets/{asset_id}/versions/{version_id}/quality-profile", tag = "assets", security(("bearerAuth" = [])), params(("asset_id" = Uuid, Path), ("version_id" = Uuid, Path)), responses((status = 200, body = QualityProfileSummary)))]
pub async fn get_quality_profile(
    State(state): State<AppState>,
    SellerUser(user): SellerUser,
    Path((asset_id, version_id)): Path<(Uuid, Uuid)>,
) -> Result<Json<QualityProfileSummary>, ApiError> {
    require_permission(
        &state,
        &user,
        "quality_profile:read_own",
        ResourceKind::Asset,
        Some(asset_id),
    )
    .await?;
    let svc = asset_service(&state)?;
    Ok(Json(
        svc.get_quality_profile(user.user_id, asset_id, version_id)
            .await
            .map_err(map_asset_error)?,
    ))
}

#[utoipa::path(post, path = "/api/v1/seller/assets/{asset_id}/versions/{version_id}/submit-review", tag = "assets", security(("bearerAuth" = [])), params(("asset_id" = Uuid, Path), ("version_id" = Uuid, Path)), responses((status = 200, body = app_assets::ReviewRecordSummary)))]
pub async fn submit_review(
    State(state): State<AppState>,
    SellerUser(user): SellerUser,
    headers: HeaderMap,
    Path((asset_id, version_id)): Path<(Uuid, Uuid)>,
) -> Result<Json<app_assets::ReviewRecordSummary>, ApiError> {
    let request_id = request_id_from_headers(&headers);
    let correlation_id = correlation_id_from_headers(&headers);
    require_permission_with_request(
        &state,
        &user,
        "asset:review.submit",
        ResourceKind::Asset,
        Some(asset_id),
        request_id.clone(),
    )
    .await?;
    if let Some(redis) = &state.redis {
        let rate_key = format!("review:rate:submit:{}:{}", user.user_id, asset_id);
        let current = redis
            .incr_with_ttl(&rate_key, std::time::Duration::from_secs(60))
            .await
            .map_err(|_| ApiError::InternalServerError)?;
        if current > 5 {
            return Err(ApiError::too_many_requests(
                "submit review is rate limited, retry later",
            ));
        }
    }
    let idempotency_key = headers
        .get("Idempotency-Key")
        .or_else(|| headers.get("idempotency-key"))
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    let svc = asset_service(&state)?;
    let out = svc
        .submit_review(
            user.user_id,
            asset_id,
            version_id,
            idempotency_key,
            request_id,
            correlation_id,
        )
        .await
        .map_err(map_asset_error)?;
    if let Some(redis) = &state.redis {
        let _ = redis.del(&review_summary_cache_key(asset_id)).await;
    }
    invalidate_review_queue_caches(&state).await?;
    Ok(Json(out))
}

#[derive(Debug, serde::Deserialize, ToSchema)]
pub struct ReviewQueueQuery {
    pub status: Option<String>,
    pub page: Option<i64>,
    pub page_size: Option<i64>,
    pub filter: Option<String>,
}

#[utoipa::path(get, path = "/api/v1/admin/assets/review-queue", tag = "assets", security(("bearerAuth" = [])), responses((status = 200, body = [app_assets::ReviewRecordSummary])))]
pub async fn review_queue(
    State(state): State<AppState>,
    AdminUser(admin): AdminUser,
    Query(q): Query<ReviewQueueQuery>,
) -> Result<Json<Vec<app_assets::ReviewRecordSummary>>, ApiError> {
    require_permission(
        &state,
        &admin,
        "admin:review.asset.list",
        ResourceKind::Admin,
        None,
    )
    .await?;
    let status = q.status.unwrap_or_else(|| "pending_review".to_string());
    let page = q.page.unwrap_or(1).max(1);
    let page_size = q.page_size.unwrap_or(100).clamp(1, 500);
    let filter = q.filter.unwrap_or_else(|| "default".to_string());
    let cache_key = review_queue_cache_key(&status, page, page_size, &filter);
    if let Some(redis) = &state.redis
        && let Some(cached) = redis
            .get_string(&cache_key)
            .await
            .map_err(|_| ApiError::InternalServerError)?
    {
        let parsed: Vec<app_assets::ReviewRecordSummary> =
            serde_json::from_str(&cached).map_err(|_| ApiError::InternalServerError)?;
        return Ok(Json(parsed));
    }
    let svc = asset_service(&state)?;
    let mut out = svc.list_review_queue().await.map_err(map_asset_error)?;
    out.retain(|item| item.review_status == status);
    let start = ((page - 1) * page_size) as usize;
    let end = (start + page_size as usize).min(out.len());
    let out = if start >= out.len() {
        Vec::new()
    } else {
        out[start..end].to_vec()
    };
    if let Some(redis) = &state.redis
        && let Ok(data) = serde_json::to_string(&out)
    {
        let _ = redis
            .set_string_ex(&cache_key, &data, std::time::Duration::from_secs(30))
            .await;
    }
    Ok(Json(out))
}

#[utoipa::path(get, path = "/api/v1/admin/assets/{asset_id}/versions/{version_id}/review", tag = "assets", security(("bearerAuth" = [])), params(("asset_id" = Uuid, Path), ("version_id" = Uuid, Path)), responses((status = 200, body = app_assets::ReviewRecordSummary)))]
pub async fn get_review(
    State(state): State<AppState>,
    AdminUser(admin): AdminUser,
    Path((asset_id, version_id)): Path<(Uuid, Uuid)>,
) -> Result<Json<app_assets::ReviewRecordSummary>, ApiError> {
    require_permission(
        &state,
        &admin,
        "admin:review.asset.read",
        ResourceKind::Admin,
        Some(asset_id),
    )
    .await?;
    let cache_key = review_summary_cache_key(asset_id);
    if let Some(redis) = &state.redis
        && let Some(cached) = redis
            .get_string(&cache_key)
            .await
            .map_err(|_| ApiError::InternalServerError)?
    {
        let parsed: app_assets::ReviewRecordSummary =
            serde_json::from_str(&cached).map_err(|_| ApiError::InternalServerError)?;
        if parsed.version_id == version_id {
            return Ok(Json(parsed));
        }
    }
    let svc = asset_service(&state)?;
    let out = svc
        .get_review(asset_id, version_id)
        .await
        .map_err(map_asset_error)?;
    if let Some(redis) = &state.redis {
        let lock_key = format!("review:lock:{}", out.id);
        let _ = redis
            .set_nx_ex(
                &lock_key,
                &admin.user_id.to_string(),
                Duration::from_secs(300),
            )
            .await;
    }
    if let Some(redis) = &state.redis
        && let Ok(data) = serde_json::to_string(&out)
    {
        let _ = redis
            .set_string_ex(&cache_key, &data, std::time::Duration::from_secs(60))
            .await;
    }
    Ok(Json(out))
}

#[utoipa::path(post, path = "/api/v1/admin/assets/{asset_id}/versions/{version_id}/approve", tag = "assets", security(("bearerAuth" = [])), params(("asset_id" = Uuid, Path), ("version_id" = Uuid, Path)), responses((status = 200, body = app_assets::ReviewRecordSummary)))]
pub async fn approve_review(
    State(state): State<AppState>,
    AdminUser(admin): AdminUser,
    headers: HeaderMap,
    Path((asset_id, version_id)): Path<(Uuid, Uuid)>,
) -> Result<Json<app_assets::ReviewRecordSummary>, ApiError> {
    let request_id = request_id_from_headers(&headers);
    let correlation_id = correlation_id_from_headers(&headers);
    require_permission_with_request(
        &state,
        &admin,
        "admin:review.asset.decide",
        ResourceKind::Admin,
        Some(asset_id),
        request_id.clone(),
    )
    .await?;
    let svc = asset_service(&state)?;
    let out = svc
        .approve_review(
            admin.user_id,
            asset_id,
            version_id,
            request_id,
            correlation_id,
        )
        .await
        .map_err(map_asset_error)?;
    if let Some(redis) = &state.redis {
        let _ = redis.del(&review_summary_cache_key(asset_id)).await;
    }
    invalidate_review_queue_caches(&state).await?;
    Ok(Json(out))
}

#[utoipa::path(post, path = "/api/v1/admin/assets/{asset_id}/versions/{version_id}/reject", tag = "assets", security(("bearerAuth" = [])), params(("asset_id" = Uuid, Path), ("version_id" = Uuid, Path)), request_body = RejectReviewRequest, responses((status = 200, body = app_assets::ReviewRecordSummary)))]
pub async fn reject_review(
    State(state): State<AppState>,
    AdminUser(admin): AdminUser,
    headers: HeaderMap,
    Path((asset_id, version_id)): Path<(Uuid, Uuid)>,
    Json(req): Json<RejectReviewRequest>,
) -> Result<Json<app_assets::ReviewRecordSummary>, ApiError> {
    let request_id = request_id_from_headers(&headers);
    let correlation_id = correlation_id_from_headers(&headers);
    require_permission_with_request(
        &state,
        &admin,
        "admin:review.asset.decide",
        ResourceKind::Admin,
        Some(asset_id),
        request_id.clone(),
    )
    .await?;
    let svc = asset_service(&state)?;
    let out = svc
        .reject_review(
            admin.user_id,
            asset_id,
            version_id,
            req,
            request_id,
            correlation_id,
        )
        .await
        .map_err(map_asset_error)?;
    if let Some(redis) = &state.redis {
        let _ = redis.del(&review_summary_cache_key(asset_id)).await;
    }
    invalidate_review_queue_caches(&state).await?;
    Ok(Json(out))
}

#[utoipa::path(post, path = "/api/v1/admin/assets/{asset_id}/versions/{version_id}/request-changes", tag = "assets", security(("bearerAuth" = [])), params(("asset_id" = Uuid, Path), ("version_id" = Uuid, Path)), request_body = RequestChangesReviewRequest, responses((status = 200, body = app_assets::ReviewRecordSummary)))]
pub async fn request_changes_review(
    State(state): State<AppState>,
    AdminUser(admin): AdminUser,
    headers: HeaderMap,
    Path((asset_id, version_id)): Path<(Uuid, Uuid)>,
    Json(req): Json<RequestChangesReviewRequest>,
) -> Result<Json<app_assets::ReviewRecordSummary>, ApiError> {
    let request_id = request_id_from_headers(&headers);
    let correlation_id = correlation_id_from_headers(&headers);
    require_permission_with_request(
        &state,
        &admin,
        "admin:review.asset.decide",
        ResourceKind::Admin,
        Some(asset_id),
        request_id.clone(),
    )
    .await?;
    let svc = asset_service(&state)?;
    let out = svc
        .request_changes_review(
            admin.user_id,
            asset_id,
            version_id,
            req,
            request_id,
            correlation_id,
        )
        .await
        .map_err(map_asset_error)?;
    if let Some(redis) = &state.redis {
        let _ = redis.del(&review_summary_cache_key(asset_id)).await;
    }
    invalidate_review_queue_caches(&state).await?;
    Ok(Json(out))
}

#[utoipa::path(post, path = "/api/v1/admin/assets/{asset_id}/suspend", tag = "assets", security(("bearerAuth" = [])), params(("asset_id" = Uuid, Path)), responses((status = 200, body = AssetSummary)))]
pub async fn suspend_asset(
    State(state): State<AppState>,
    AdminUser(admin): AdminUser,
    Path(asset_id): Path<Uuid>,
) -> Result<Json<AssetSummary>, ApiError> {
    require_permission(
        &state,
        &admin,
        "asset:suspend",
        ResourceKind::Asset,
        Some(asset_id),
    )
    .await?;
    let svc = asset_service(&state)?;
    Ok(Json(
        svc.suspend_asset(admin.user_id, asset_id)
            .await
            .map_err(map_asset_error)?,
    ))
}

#[utoipa::path(get, path = "/api/v1/public/assets", tag = "public-assets", responses((status = 200, body = [PublicAssetSummary])))]
pub async fn list_public_assets(
    State(state): State<AppState>,
) -> Result<Json<Vec<PublicAssetSummary>>, ApiError> {
    let svc = asset_service(&state)?;
    Ok(Json(
        svc.list_public_assets().await.map_err(map_asset_error)?,
    ))
}

#[utoipa::path(get, path = "/api/v1/public/assets/{slug}", tag = "public-assets", params(("slug" = String, Path)), responses((status = 200, body = PublicAssetSummary)))]
pub async fn get_public_asset(
    State(state): State<AppState>,
    Path(slug): Path<String>,
) -> Result<Json<PublicAssetSummary>, ApiError> {
    let svc = asset_service(&state)?;
    Ok(Json(
        svc.get_public_asset(&slug).await.map_err(map_asset_error)?,
    ))
}

#[utoipa::path(get, path = "/api/v1/public/assets/{slug}/quality-summary", tag = "public-assets", params(("slug" = String, Path)), responses((status = 200, body = QualityProfileSummary)))]
pub async fn get_public_quality_summary(
    State(state): State<AppState>,
    Path(slug): Path<String>,
) -> Result<Json<QualityProfileSummary>, ApiError> {
    let svc = asset_service(&state)?;
    Ok(Json(
        svc.get_public_quality_summary(&slug)
            .await
            .map_err(map_asset_error)?,
    ))
}

#[utoipa::path(get, path = "/api/v1/public/assets/{slug}/schema-summary", tag = "public-assets", params(("slug" = String, Path)), responses((status = 200, body = [TableSummary])))]
pub async fn get_public_schema_summary(
    State(state): State<AppState>,
    Path(slug): Path<String>,
) -> Result<Json<Vec<TableSummary>>, ApiError> {
    let svc = asset_service(&state)?;
    Ok(Json(
        svc.get_public_schema_summary(&slug)
            .await
            .map_err(map_asset_error)?,
    ))
}
