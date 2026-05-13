use utoipa::OpenApi;

use super::ApiDocProvider;
use crate::routes::authz::{
    AssignRoleRequest, MePermissionsResponse, PermissionResponse, RoleResponse,
    SellerProfileRequest, UserRolesResponse,
};

#[derive(OpenApi)]
#[openapi(
    paths(
        crate::routes::authz::me_permissions,
        crate::routes::authz::list_roles,
        crate::routes::authz::list_permissions,
        crate::routes::authz::get_user_roles,
        crate::routes::authz::assign_user_role,
        crate::routes::authz::revoke_user_role,
        crate::routes::authz::seller_profile,
    ),
    components(
        schemas(
            MePermissionsResponse,
            RoleResponse,
            PermissionResponse,
            UserRolesResponse,
            AssignRoleRequest,
            SellerProfileRequest,
        )
    ),
    tags((name = "authz", description = "Authorization and permission management endpoints"))
)]
pub struct AuthzApiDoc;

impl ApiDocProvider for AuthzApiDoc {
    fn as_openapi(&self) -> utoipa::openapi::OpenApi {
        <AuthzApiDoc as OpenApi>::openapi()
    }

    fn get_name(&self) -> &'static str {
        "AuthzApiDoc"
    }
}
