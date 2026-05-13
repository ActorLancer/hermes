use app_auth::{
    AuthAuditLogItem, CaptchaResponse, ChangePasswordRequest, EmailCodeResponse,
    ForgotPasswordEmailCodeRequest, LoginStartRequest, LoginStartResponse, LoginVerifyRequest,
    LoginVerifyResponse, LogoutRequest, MessageResponse, RefreshRequest, RefreshResponse,
    RegisterEmailCodeRequest, RegisterRequest, RegisterResponse, ResetPasswordRequest,
    UserPublicInfo,
};
use utoipa::{
    Modify, OpenApi,
    openapi::security::{HttpAuthScheme, HttpBuilder, SecurityScheme},
};

use super::ApiDocProvider;

/// 13个认证端点覆盖全生命周期:
/// - 认证：创建验证码、发送注册邮件验证码、注册、登录开始、登录验证、刷新令牌，`create_captcha` → `send_register_email_code` → `register`
/// - 登录：`login_start` → `login_verify`
/// - 密码重置：发送忘记密码邮件验证码、重置密码，`send_forgot_password_email_code` → `reset_password`
/// - 个人信息：获取个人信息、退出登录，`refresh` → `logout` / `me`
/// - 密码修改：发送修改密码邮件验证码、修改密码，`send_change_password_email_code` → `change_password`
/// - 审计：获取用登录认证审计日志，`my_auth_audit_logs` / `admin_auth_audit_logs`
#[derive(OpenApi)]
#[openapi(
    paths(
        crate::routes::auth::create_captcha,
        crate::routes::auth::send_register_email_code,
        crate::routes::auth::register,
        crate::routes::auth::login_start,
        crate::routes::auth::login_verify,
        crate::routes::auth::refresh,
        crate::routes::auth::send_forgot_password_email_code,
        crate::routes::auth::reset_password,
        crate::routes::auth::me,
        crate::routes::auth::logout,
        crate::routes::auth::send_change_password_email_code,
        crate::routes::auth::change_password,
        crate::routes::auth::my_auth_audit_logs,
        crate::routes::auth::admin_auth_audit_logs,
    ),
    components(
        schemas(
            CaptchaResponse,
            RegisterEmailCodeRequest,
            EmailCodeResponse,
            RegisterRequest,
            RegisterResponse,
            LoginStartRequest,
            LoginStartResponse,
            LoginVerifyRequest,
            LoginVerifyResponse,
            RefreshRequest,
            RefreshResponse,
            LogoutRequest,
            ForgotPasswordEmailCodeRequest,
            ResetPasswordRequest,
            ChangePasswordRequest,
            MessageResponse,
            UserPublicInfo,
            AuthAuditLogItem,
        )
    ),
    modifiers(&AuthSecurityAddon),
    tags((name = "auth", description = "Authentication endpoints"))
)]
pub struct AuthApiDoc;

pub struct AuthSecurityAddon;

// 运行时修改 OpenAPI 文档
impl Modify for AuthSecurityAddon {
    fn modify(&self, openapi: &mut utoipa::openapi::OpenApi) {
        let components = openapi
            .components
            .get_or_insert_with(utoipa::openapi::Components::new);
        components.add_security_scheme(
            "bearerAuth",
            SecurityScheme::Http(
                HttpBuilder::new()
                    .scheme(HttpAuthScheme::Bearer)
                    .bearer_format("JWT")
                    .build(),
            ),
        );
    }
}

impl ApiDocProvider for AuthApiDoc {
    fn as_openapi(&self) -> utoipa::openapi::OpenApi {
        <AuthApiDoc as OpenApi>::openapi()
    }

    fn get_name(&self) -> &'static str {
        "AuthApiDoc"
    }
}
