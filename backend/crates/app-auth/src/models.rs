use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use utoipa::ToSchema;
use uuid::Uuid;

use domain_user::UserRole;

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct CaptchaResponse {
    pub captcha_id: Uuid,
    pub image_base64: String,
    pub expires_in: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct MessageResponse {
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct EmailCodeResponse {
    pub message: String,
    pub expires_in: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct LoginStartResponse {
    pub challenge_id: Uuid,
    pub email_masked: String,
    pub expires_in: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct UserPublicInfo {
    pub id: Uuid,
    pub username: String,
    pub email: String,
    pub role: UserRole,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct DashboardInfo {
    pub role: UserRole,
    pub redirect_path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct LoginVerifyResponse {
    pub access_token: String,
    pub refresh_token: String,
    pub token_type: String,
    pub expires_in: u64,
    pub user: UserPublicInfo,
    pub dashboard: DashboardInfo,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct RefreshResponse {
    pub access_token: String,
    pub refresh_token: String,
    pub token_type: String,
    pub expires_in: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct RegisterEmailCodeRequest {
    pub username: String,
    pub email: String,
    pub captcha_id: Uuid,
    pub captcha_answer: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct RegisterRequest {
    pub username: String,
    pub email: String,
    pub display_name: String,
    pub password: String,
    pub role: UserRole,
    pub email_code: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct RegisterResponse {
    pub message: String,
    pub user: UserPublicInfo,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct LoginStartRequest {
    pub account: String,
    pub password: String,
    pub captcha_id: Uuid,
    pub captcha_answer: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct LoginVerifyRequest {
    pub challenge_id: Uuid,
    pub email_code: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct RefreshRequest {
    pub refresh_token: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct LogoutRequest {
    pub refresh_token: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ForgotPasswordEmailCodeRequest {
    pub account: String,
    pub captcha_id: Uuid,
    pub captcha_answer: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ResetPasswordRequest {
    pub account: String,
    pub email_code: String,
    pub new_password: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ChangePasswordEmailCodeRequest {}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ChangePasswordRequest {
    pub old_password: String,
    pub new_password: String,
    pub email_code: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct AuthAuditLogItem {
    pub id: Uuid,
    pub event_type: String,
    pub success: bool,
    pub failure_code: Option<String>,
    pub failure_message: Option<String>,
    pub request_id: Option<String>,
    pub created_at: String,
}

#[derive(Debug, Clone)]
pub struct AuthRequestContext {
    pub ip_address: Option<String>,
    pub user_agent: Option<String>,
    pub request_id: Option<String>,
}

#[derive(Debug, Clone)]
pub struct CurrentUser {
    pub user_id: Uuid,
    pub username: String,
    pub role: UserRole,
    pub session_id: Uuid,
    pub jti: Uuid,
    pub exp: i64,
    pub status: String,
    pub email_verified: bool,
}

#[derive(Debug, Clone)]
pub struct AccessTokenClaims {
    pub sub: Uuid,
    pub username: String,
    pub role: UserRole,
    pub sid: Uuid,
    pub jti: Uuid,
    pub exp: i64,
    pub status: String,
    pub email_verified: bool,
}

#[derive(Debug, Clone)]
pub struct RefreshTokenRecord {
    pub id: Uuid,
    pub user_id: Uuid,
    pub session_id: Uuid,
    pub token_hash: String,
    pub expires_at: OffsetDateTime,
    pub revoked_at: Option<OffsetDateTime>,
}

#[derive(Debug, Clone)]
pub struct UserAuthRecord {
    pub id: Uuid,
    pub username: String,
    pub email: String,
    pub email_normalized: String,
    pub display_name: String,
    pub role: UserRole,
    pub status: String,
    pub email_verified_at: Option<OffsetDateTime>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LoginChallenge {
    pub challenge_id: Uuid,
    pub user_id: Uuid,
    pub email_normalized: String,
    pub email_masked: String,
    pub role: UserRole,
}

#[derive(Debug, Clone)]
pub struct NewUserRecord {
    pub username: String,
    pub email: String,
    pub email_normalized: String,
    pub display_name: String,
    pub role: UserRole,
    pub email_verified_at: OffsetDateTime,
}

#[derive(Debug, Clone)]
pub enum EmailCodePurpose {
    Register,
    Login,
    ForgotPassword,
    ResetPassword,
    ChangePassword,
}

impl EmailCodePurpose {
    pub fn as_str(&self) -> &'static str {
        match self {
            EmailCodePurpose::Register => "register",
            EmailCodePurpose::Login => "login",
            EmailCodePurpose::ForgotPassword => "forgot_password",
            EmailCodePurpose::ResetPassword => "reset_password",
            EmailCodePurpose::ChangePassword => "change_password",
        }
    }
}
