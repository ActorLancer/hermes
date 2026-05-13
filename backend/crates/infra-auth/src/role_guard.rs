use app_auth::{AppAuthError, AppAuthResult, CurrentUser, RoleGuard};
use domain_user::UserRole;

#[derive(Clone, Default)]
pub struct SimpleRoleGuard;

impl RoleGuard for SimpleRoleGuard {
    fn require_buyer(&self, user: &CurrentUser) -> AppAuthResult<()> {
        if user.role == UserRole::Buyer {
            Ok(())
        } else {
            Err(AppAuthError::PermissionDenied)
        }
    }

    fn require_seller(&self, user: &CurrentUser) -> AppAuthResult<()> {
        if user.role == UserRole::Seller {
            Ok(())
        } else {
            Err(AppAuthError::PermissionDenied)
        }
    }

    fn require_admin(&self, user: &CurrentUser) -> AppAuthResult<()> {
        if user.role == UserRole::Admin {
            Ok(())
        } else {
            Err(AppAuthError::PermissionDenied)
        }
    }
}
