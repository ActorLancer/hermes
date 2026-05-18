use app_authz::{AuthorizationService, RoleAssignmentView};
use axum::{
    Json,
    extract::{Path, State},
    routing::{delete, get, post},
};
use domain_authz::{Actor, AuthzError, AuthzRequest, ResourceKind, ResourceRef, RoleCode};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::{
    error::ApiError,
    extractors::current_user::{AdminUser, AuthenticatedUser, SellerUser},
    state::AppState,
};

pub fn me_authz_router(state: AppState) -> axum::Router<AppState> {
    axum::Router::new()
        .route("/permissions", get(me_permissions))
        .route("/seller-profile", post(seller_profile))
        .with_state(state)
}

pub fn admin_authz_router(state: AppState) -> axum::Router<AppState> {
    axum::Router::new()
        .route("/authz/roles", get(list_roles))
        .route("/authz/permissions", get(list_permissions))
        .route("/users/{user_id}/roles", get(get_user_roles))
        .route("/users/{user_id}/roles", post(assign_user_role))
        .route(
            "/users/{user_id}/roles/{role_code}",
            delete(revoke_user_role),
        )
        .with_state(state)
}

#[derive(Debug, Serialize, ToSchema)]
pub struct MePermissionsResponse {
    pub user_id: Uuid,
    pub roles: Vec<String>,
    pub permissions: Vec<String>,
    pub policy_version: i64,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct RoleResponse {
    pub code: String,
    pub name: String,
    pub description: Option<String>,
    pub is_assignable: bool,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct PermissionResponse {
    pub code: String,
    pub resource_kind: String,
    pub action: String,
    pub description: Option<String>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct UserRolesResponse {
    pub user_id: Uuid,
    pub roles: Vec<String>,
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct AssignRoleRequest {
    pub role_code: String,
    pub reason: Option<String>,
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

async fn require_permission(
    state: &AppState,
    user: &app_auth::CurrentUser,
    permission: &str,
    request_id: Option<String>,
) -> Result<(), ApiError> {
    state
        .authz_service
        .require(AuthzRequest {
            actor: Some(to_actor(user)),
            action: permission.to_string(),
            resource: ResourceRef {
                kind: ResourceKind::Authz,
                id: None,
            },
            context: None,
            request_id,
            correlation_id: None,
            ip_address: None,
            user_agent: None,
        })
        .await
        .map_err(map_authz_error)
}

// 获取当前用户权限
#[utoipa::path(
    get,
    path = "/api/v1/me/permissions",
    tag = "authz",
    security(("bearerAuth" = [])),
    summary = "Get current user effective permissions",
    description = "Returns effective single role, flattened permissions and current authz policy version for the authenticated user.",
    responses((status = 200, body = MePermissionsResponse))
)]
pub async fn me_permissions(
    State(state): State<AppState>,
    AuthenticatedUser(user): AuthenticatedUser,
) -> Result<Json<MePermissionsResponse>, ApiError> {
    let snap = state
        .authz_service
        .get_user_permission_snapshot(user.user_id)
        .await
        .map_err(map_authz_error)?;

    Ok(Json(MePermissionsResponse {
        user_id: snap.user_id,
        roles: snap.roles.into_iter().map(|v| v.to_string()).collect(),
        permissions: snap
            .permissions
            .into_iter()
            .map(|v| v.to_string())
            .collect(),
        policy_version: snap.policy_version,
    }))
}

#[utoipa::path(
    get,
    path = "/api/v1/admin/authz/roles",
    tag = "authz",
    security(("bearerAuth" = [])),
    summary = "List role definitions",
    description = "Admin permission catalog endpoint used by backend consoles to render role and assignment capabilities.",
    responses((status = 200, body = [RoleResponse]))
)]
pub async fn list_roles(
    State(state): State<AppState>,
    AdminUser(user): AdminUser,
) -> Result<Json<Vec<RoleResponse>>, ApiError> {
    require_permission(&state, &user, "authz:permission_read", None).await?;
    let rows = state
        .authz_service
        .list_roles()
        .await
        .map_err(map_authz_error)?;
    Ok(Json(
        rows.into_iter()
            .map(|r| RoleResponse {
                code: r.code.to_string(),
                name: r.name,
                description: r.description,
                is_assignable: r.is_assignable,
            })
            .collect(),
    ))
}

#[utoipa::path(
    get,
    path = "/api/v1/admin/authz/permissions",
    tag = "authz",
    security(("bearerAuth" = [])),
    summary = "List permission definitions",
    description = "Admin read-only endpoint to inspect permission matrix and resource/action mappings used by AuthorizationService.",
    responses((status = 200, body = [PermissionResponse]))
)]
pub async fn list_permissions(
    State(state): State<AppState>,
    AdminUser(user): AdminUser,
) -> Result<Json<Vec<PermissionResponse>>, ApiError> {
    require_permission(&state, &user, "authz:permission_read", None).await?;
    let rows = state
        .authz_service
        .list_permissions()
        .await
        .map_err(map_authz_error)?;
    Ok(Json(
        rows.into_iter()
            .map(|r| PermissionResponse {
                code: r.code.to_string(),
                resource_kind: r.resource_kind,
                action: r.action,
                description: r.description,
            })
            .collect(),
    ))
}

#[utoipa::path(
    get,
    path = "/api/v1/admin/users/{user_id}/roles",
    tag = "authz",
    security(("bearerAuth" = [])),
    summary = "Get user role",
    description = "Admin endpoint to inspect the target user's current active role under single-role model.",
    params(("user_id" = Uuid, Path, description = "Target user id")),
    responses((status = 200, body = UserRolesResponse))
)]
pub async fn get_user_roles(
    State(state): State<AppState>,
    AdminUser(user): AdminUser,
    Path(user_id): Path<Uuid>,
) -> Result<Json<UserRolesResponse>, ApiError> {
    require_permission(&state, &user, "authz:permission_read", None).await?;
    let roles = state
        .authz_service
        .list_user_roles(user_id)
        .await
        .map_err(map_authz_error)?;
    Ok(Json(UserRolesResponse {
        user_id,
        roles: roles.into_iter().map(|r| r.to_string()).collect(),
    }))
}

#[utoipa::path(
    post,
    path = "/api/v1/admin/users/{user_id}/roles",
    tag = "authz",
    security(("bearerAuth" = [])),
    summary = "Assign user role",
    description = "Admin-only role mutation endpoint. Writes assignment audit trail and outbox events for cache invalidation.",
    params(("user_id" = Uuid, Path, description = "Target user id")),
    request_body = AssignRoleRequest,
    responses((status = 200, body = UserRolesResponse))
)]
pub async fn assign_user_role(
    State(state): State<AppState>,
    AdminUser(user): AdminUser,
    Path(user_id): Path<Uuid>,
    Json(req): Json<AssignRoleRequest>,
) -> Result<Json<UserRolesResponse>, ApiError> {
    require_permission(&state, &user, "authz:role_assign", None).await?;

    let role_code = req
        .role_code
        .parse::<RoleCode>()
        .map_err(ApiError::bad_request)?;

    state
        .authz_service
        .assign_role(&to_actor(&user), user_id, role_code, req.reason.as_deref())
        .await
        .map_err(map_authz_error)?;

    let roles = state
        .authz_service
        .list_user_roles(user_id)
        .await
        .map_err(map_authz_error)?;
    Ok(Json(UserRolesResponse {
        user_id,
        roles: roles.into_iter().map(|r| r.to_string()).collect(),
    }))
}

#[utoipa::path(
    delete,
    path = "/api/v1/admin/users/{user_id}/roles/{role_code}",
    tag = "authz",
    security(("bearerAuth" = [])),
    summary = "Revoke user role",
    description = "Admin-only role revoke endpoint. In single-role mode, revoked users fallback to buyer role while preserving audit trail.",
    params(
        ("user_id" = Uuid, Path, description = "Target user id"),
        ("role_code" = String, Path, description = "Role code to revoke")
    ),
    responses((status = 200, body = UserRolesResponse))
)]
pub async fn revoke_user_role(
    State(state): State<AppState>,
    AdminUser(user): AdminUser,
    Path((user_id, role_code)): Path<(Uuid, String)>,
) -> Result<Json<UserRolesResponse>, ApiError> {
    require_permission(&state, &user, "authz:role_revoke", None).await?;

    let role = role_code
        .parse::<RoleCode>()
        .map_err(ApiError::bad_request)?;
    state
        .authz_service
        .revoke_role(
            &to_actor(&user),
            user_id,
            role,
            Some("revoked by admin api"),
        )
        .await
        .map_err(map_authz_error)?;

    let roles: Vec<RoleAssignmentView> = state
        .authz_service
        .list_user_roles(user_id)
        .await
        .map_err(map_authz_error)?
        .into_iter()
        .map(|role_code| RoleAssignmentView { role_code })
        .collect();

    Ok(Json(UserRolesResponse {
        user_id,
        roles: roles.into_iter().map(|r| r.role_code.to_string()).collect(),
    }))
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct SellerProfileRequest {
    pub reason: Option<String>,
}

// TODO(NOT IMPLEMENTED): 不属于 Phase 3.2 范围的设计要求
// 卖家入驻/资料提交等功能需要完整实现这个接口
#[utoipa::path(
    post,
    path = "/api/v1/me/seller-profile",
    tag = "authz",
    security(("bearerAuth" = [])),
    summary = "Apply for seller role",
    description = "Placeholder endpoint for seller profile submission. Returns 501 Not Implemented until seller onboarding is built.",
    responses(
        (status = 501, description = "Not implemented yet"),
        (status = 401, description = "Authentication required")
    )
)]
pub async fn seller_profile(
    SellerUser(_user): SellerUser,
) -> Result<(axum::http::StatusCode, Json<serde_json::Value>), ApiError> {
    Ok((
        axum::http::StatusCode::NOT_IMPLEMENTED,
        Json(serde_json::json!({
            "message": "seller profile is not yet available",
            "status": "not_implemented"
        })),
    ))
}
