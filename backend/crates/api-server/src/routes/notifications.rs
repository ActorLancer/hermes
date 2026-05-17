use std::time::Duration;

use axum::{
    Json, Router,
    extract::{Path, Query, State},
    routing::{get, post},
};
use domain_authz::ResourceKind;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::Row;
use time::OffsetDateTime;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::{
    error::ApiError, extractors::current_user::AuthenticatedUser,
    routes::assets::require_permission, state::AppState,
};

pub fn notification_router(state: AppState) -> Router<AppState> {
    Router::new()
        .route("/notifications", get(list_notifications))
        .route(
            "/notifications/{notification_id}/read",
            post(mark_notification_read),
        )
        .route("/notifications/read-all", post(mark_all_notifications_read))
        .route(
            "/notification-preferences",
            get(get_notification_preferences).put(update_notification_preferences),
        )
        .with_state(state)
}

#[derive(Debug, Clone, Deserialize, ToSchema)]
pub struct NotificationQuery {
    pub status: Option<String>,
    #[serde(default = "default_page")]
    pub page: i64,
    #[serde(default = "default_page_size")]
    pub page_size: i64,
}

const fn default_page() -> i64 {
    1
}

const fn default_page_size() -> i64 {
    20
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct NotificationItem {
    pub id: Uuid,
    pub notification_type: String,
    pub title: String,
    pub body: String,
    pub status: String,
    pub link_url: Option<String>,
    pub payload: Value,
    pub related_resource_type: Option<String>,
    pub related_resource_id: Option<Uuid>,
    pub created_at: OffsetDateTime,
    pub read_at: Option<OffsetDateTime>,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct NotificationListResponse {
    pub unread_count: i64,
    pub items: Vec<NotificationItem>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct NotificationPreferencesDto {
    pub asset_review_email_enabled: bool,
    pub asset_review_in_app_enabled: bool,
    pub system_email_enabled: bool,
}

fn sqlx_pool(state: &AppState) -> Result<&sqlx::PgPool, ApiError> {
    state.db.sqlx.as_ref().ok_or(ApiError::InternalServerError)
}

async fn unread_count(state: &AppState, user_id: Uuid) -> Result<i64, ApiError> {
    if let Some(redis) = &state.redis {
        let cache_key = format!("notification:unread_count:{user_id}");
        if let Some(v) = redis
            .get_string(&cache_key)
            .await
            .map_err(|_| ApiError::InternalServerError)?
            && let Ok(parsed) = v.parse::<i64>()
        {
            return Ok(parsed);
        }
        let cnt: i64 = sqlx::query_scalar(
            "SELECT COUNT(1)::bigint FROM notifications WHERE user_id=$1 AND status='unread'",
        )
        .bind(user_id)
        .fetch_one(sqlx_pool(state)?)
        .await
        .map_err(|_| ApiError::InternalServerError)?;
        redis
            .set_string_ex(&cache_key, &cnt.to_string(), Duration::from_secs(300))
            .await
            .map_err(|_| ApiError::InternalServerError)?;
        return Ok(cnt);
    }
    sqlx::query_scalar(
        "SELECT COUNT(1)::bigint FROM notifications WHERE user_id=$1 AND status='unread'",
    )
    .bind(user_id)
    .fetch_one(sqlx_pool(state)?)
    .await
    .map_err(|_| ApiError::InternalServerError)
}

async fn invalidate_unread_cache(state: &AppState, user_id: Uuid) -> Result<(), ApiError> {
    if let Some(redis) = &state.redis {
        let cache_key = format!("notification:unread_count:{user_id}");
        let _ = redis
            .del(&cache_key)
            .await
            .map_err(|_| ApiError::InternalServerError)?;
    }
    Ok(())
}

#[utoipa::path(get, path = "/api/v1/notifications", tag = "notifications", security(("bearerAuth" = [])), params(("status" = Option<String>, Query), ("page" = Option<i64>, Query), ("page_size" = Option<i64>, Query)), responses((status = 200, body = NotificationListResponse)))]
pub async fn list_notifications(
    State(state): State<AppState>,
    AuthenticatedUser(user): AuthenticatedUser,
    Query(mut q): Query<NotificationQuery>,
) -> Result<Json<NotificationListResponse>, ApiError> {
    require_permission(
        &state,
        &user,
        "notification:read_own",
        ResourceKind::Notification,
        None,
    )
    .await?;
    q.page = q.page.max(1);
    q.page_size = q.page_size.clamp(1, 100);
    let offset = (q.page - 1) * q.page_size;
    let rows = sqlx::query(
        r#"
        SELECT id, notification_type, title, body, status, link_url, payload,
               related_resource_type, related_resource_id, created_at, read_at
        FROM notifications
        WHERE user_id=$1
          AND ($2::text IS NULL OR status=$2)
        ORDER BY created_at DESC
        LIMIT $3 OFFSET $4
        "#,
    )
    .bind(user.user_id)
    .bind(q.status)
    .bind(q.page_size)
    .bind(offset)
    .fetch_all(sqlx_pool(&state)?)
    .await
    .map_err(|_| ApiError::InternalServerError)?;

    let mut items = Vec::with_capacity(rows.len());
    for row in rows {
        items.push(NotificationItem {
            id: row
                .try_get("id")
                .map_err(|_| ApiError::InternalServerError)?,
            notification_type: row
                .try_get("notification_type")
                .map_err(|_| ApiError::InternalServerError)?,
            title: row
                .try_get("title")
                .map_err(|_| ApiError::InternalServerError)?,
            body: row
                .try_get("body")
                .map_err(|_| ApiError::InternalServerError)?,
            status: row
                .try_get("status")
                .map_err(|_| ApiError::InternalServerError)?,
            link_url: row
                .try_get("link_url")
                .map_err(|_| ApiError::InternalServerError)?,
            payload: row
                .try_get("payload")
                .map_err(|_| ApiError::InternalServerError)?,
            related_resource_type: row
                .try_get("related_resource_type")
                .map_err(|_| ApiError::InternalServerError)?,
            related_resource_id: row
                .try_get("related_resource_id")
                .map_err(|_| ApiError::InternalServerError)?,
            created_at: row
                .try_get("created_at")
                .map_err(|_| ApiError::InternalServerError)?,
            read_at: row
                .try_get("read_at")
                .map_err(|_| ApiError::InternalServerError)?,
        });
    }

    Ok(Json(NotificationListResponse {
        unread_count: unread_count(&state, user.user_id).await?,
        items,
    }))
}

#[utoipa::path(post, path = "/api/v1/notifications/{notification_id}/read", tag = "notifications", security(("bearerAuth" = [])), params(("notification_id" = Uuid, Path)), responses((status = 200)))]
pub async fn mark_notification_read(
    State(state): State<AppState>,
    AuthenticatedUser(user): AuthenticatedUser,
    Path(notification_id): Path<Uuid>,
) -> Result<Json<Value>, ApiError> {
    require_permission(
        &state,
        &user,
        "notification:mark_read_own",
        ResourceKind::Notification,
        Some(notification_id),
    )
    .await?;
    sqlx::query(
        "UPDATE notifications SET status='read', read_at=COALESCE(read_at, NOW()) WHERE id=$1 AND user_id=$2",
    )
    .bind(notification_id)
    .bind(user.user_id)
    .execute(sqlx_pool(&state)?)
    .await
    .map_err(|_| ApiError::InternalServerError)?;
    invalidate_unread_cache(&state, user.user_id).await?;
    Ok(Json(serde_json::json!({"ok": true})))
}

#[utoipa::path(post, path = "/api/v1/notifications/read-all", tag = "notifications", security(("bearerAuth" = [])), responses((status = 200)))]
pub async fn mark_all_notifications_read(
    State(state): State<AppState>,
    AuthenticatedUser(user): AuthenticatedUser,
) -> Result<Json<Value>, ApiError> {
    require_permission(
        &state,
        &user,
        "notification:mark_read_own",
        ResourceKind::Notification,
        None,
    )
    .await?;
    sqlx::query(
        "UPDATE notifications SET status='read', read_at=COALESCE(read_at, NOW()) WHERE user_id=$1 AND status='unread'",
    )
    .bind(user.user_id)
    .execute(sqlx_pool(&state)?)
    .await
    .map_err(|_| ApiError::InternalServerError)?;
    invalidate_unread_cache(&state, user.user_id).await?;
    Ok(Json(serde_json::json!({"ok": true})))
}

#[utoipa::path(get, path = "/api/v1/notification-preferences", tag = "notifications", security(("bearerAuth" = [])), responses((status = 200, body = NotificationPreferencesDto)))]
pub async fn get_notification_preferences(
    State(state): State<AppState>,
    AuthenticatedUser(user): AuthenticatedUser,
) -> Result<Json<NotificationPreferencesDto>, ApiError> {
    require_permission(
        &state,
        &user,
        "notification:read_own",
        ResourceKind::Notification,
        None,
    )
    .await?;
    let row = sqlx::query(
        r#"
        SELECT asset_review_email_enabled, asset_review_in_app_enabled, system_email_enabled
        FROM notification_preferences
        WHERE user_id = $1
        LIMIT 1
        "#,
    )
    .bind(user.user_id)
    .fetch_optional(sqlx_pool(&state)?)
    .await
    .map_err(|_| ApiError::InternalServerError)?;

    let defaults = NotificationPreferencesDto {
        asset_review_email_enabled: true,
        asset_review_in_app_enabled: true,
        system_email_enabled: true,
    };
    let Some(row) = row else {
        return Ok(Json(defaults));
    };

    Ok(Json(NotificationPreferencesDto {
        asset_review_email_enabled: row
            .try_get("asset_review_email_enabled")
            .map_err(|_| ApiError::InternalServerError)?,
        asset_review_in_app_enabled: row
            .try_get("asset_review_in_app_enabled")
            .map_err(|_| ApiError::InternalServerError)?,
        system_email_enabled: row
            .try_get("system_email_enabled")
            .map_err(|_| ApiError::InternalServerError)?,
    }))
}

#[utoipa::path(put, path = "/api/v1/notification-preferences", tag = "notifications", security(("bearerAuth" = [])), request_body = NotificationPreferencesDto, responses((status = 200, body = NotificationPreferencesDto)))]
pub async fn update_notification_preferences(
    State(state): State<AppState>,
    AuthenticatedUser(user): AuthenticatedUser,
    Json(req): Json<NotificationPreferencesDto>,
) -> Result<Json<NotificationPreferencesDto>, ApiError> {
    require_permission(
        &state,
        &user,
        "notification:manage_preferences_own",
        ResourceKind::Notification,
        None,
    )
    .await?;
    sqlx::query(
        r#"
        INSERT INTO notification_preferences (
            user_id, asset_review_email_enabled, asset_review_in_app_enabled, system_email_enabled, created_at, updated_at
        )
        VALUES ($1, $2, $3, $4, NOW(), NOW())
        ON CONFLICT (user_id)
        DO UPDATE SET
            asset_review_email_enabled = EXCLUDED.asset_review_email_enabled,
            asset_review_in_app_enabled = EXCLUDED.asset_review_in_app_enabled,
            system_email_enabled = EXCLUDED.system_email_enabled,
            updated_at = NOW()
        "#,
    )
    .bind(user.user_id)
    .bind(req.asset_review_email_enabled)
    .bind(req.asset_review_in_app_enabled)
    .bind(req.system_email_enabled)
    .execute(sqlx_pool(&state)?)
    .await
    .map_err(|_| ApiError::InternalServerError)?;
    Ok(Json(req))
}
