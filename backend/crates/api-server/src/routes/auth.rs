use app_auth::{
    AuthRequestContext, ChangePasswordRequest, EmailCodeResponse, ForgotPasswordEmailCodeRequest,
    LoginStartRequest, LoginStartResponse, LoginVerifyRequest, LoginVerifyResponse,
    MessageResponse, RefreshRequest, RefreshResponse, RegisterEmailCodeRequest, RegisterRequest,
    RegisterResponse, ResetPasswordRequest, UserPublicInfo,
};
use axum::{
    Json,
    extract::State,
    http::HeaderMap,
    routing::{get, post},
};

use crate::{
    error::ApiError,
    extractors::current_user::{AdminUser, AuthenticatedUser},
    state::AppState,
};

pub fn auth_router(state: AppState) -> axum::Router<AppState> {
    axum::Router::new()
        .route("/captcha", get(create_captcha))
        .route("/register/email-code", post(send_register_email_code))
        .route("/register", post(register))
        .route("/login/start", post(login_start))
        .route("/login/verify", post(login_verify))
        .route("/refresh", post(refresh))
        .route(
            "/password/forgot/email-code",
            post(send_forgot_password_email_code),
        )
        .route("/password/reset", post(reset_password))
        .route("/me", get(me))
        .route("/logout", post(logout))
        .route(
            "/password/change/email-code",
            post(send_change_password_email_code),
        )
        .route("/password/change", post(change_password))
        .route("/audit-logs", get(my_auth_audit_logs))
        .with_state(state)
}

pub fn admin_auth_router(state: AppState) -> axum::Router<AppState> {
    axum::Router::new()
        .route("/auth/audit-logs", get(admin_auth_audit_logs))
        .with_state(state)
}

fn make_ctx(headers: &HeaderMap) -> AuthRequestContext {
    AuthRequestContext {
        ip_address: headers
            .get("x-forwarded-for")
            .and_then(|v| v.to_str().ok())
            .map(ToOwned::to_owned),
        user_agent: headers
            .get(axum::http::header::USER_AGENT)
            .and_then(|v| v.to_str().ok())
            .map(ToOwned::to_owned),
        request_id: headers
            .get("x-request-id")
            .and_then(|v| v.to_str().ok())
            .map(ToOwned::to_owned),
    }
}

fn map_auth_err(err: app_auth::AppAuthError) -> ApiError {
    use app_auth::AppAuthError::*;
    match err {
        InvalidInput(msg) => ApiError::bad_request(msg),
        InvalidCredentials => ApiError::unauthorized("账号或密码错误"),
        InvalidCaptcha => ApiError::unprocessable_entity("图片验证码错误或已失效"),
        InvalidEmailCode => ApiError::unprocessable_entity("邮箱验证码错误或已失效"),
        TokenExpired => ApiError::unauthorized("token expired"),
        TokenBlacklisted => ApiError::unauthorized("token blacklisted"),
        PermissionDenied => ApiError::forbidden("permission denied"),
        EmailAlreadyRegistered => ApiError::conflict("email already registered"),
        UsernameAlreadyRegistered => ApiError::conflict("username already registered"),
        TooManyAttempts => ApiError::too_many_requests("too many attempts"),
        AccountNotFound => ApiError::not_found("账户未注册"),
        NotFound => ApiError::not_found("not found"),
        ServiceUnavailable(_) => ApiError::InternalServerError,
        Internal => ApiError::InternalServerError,
    }
}

#[utoipa::path(get, path = "/api/v1/auth/captcha", tag = "auth", responses((status = 200, body = app_auth::CaptchaResponse)))]
pub async fn create_captcha(
    State(state): State<AppState>,
) -> Result<Json<app_auth::CaptchaResponse>, ApiError> {
    let resp = state
        .auth_service
        .create_captcha()
        .await
        .map_err(map_auth_err)?;
    Ok(Json(resp))
}

#[utoipa::path(post, path = "/api/v1/auth/register/email-code", tag = "auth", request_body = RegisterEmailCodeRequest, responses((status = 200, body = EmailCodeResponse)))]
pub async fn send_register_email_code(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<RegisterEmailCodeRequest>,
) -> Result<Json<EmailCodeResponse>, ApiError> {
    let resp = state
        .auth_service
        .send_register_email_code(req, make_ctx(&headers))
        .await
        .map_err(map_auth_err)?;
    Ok(Json(resp))
}

#[utoipa::path(post, path = "/api/v1/auth/register", tag = "auth", request_body = RegisterRequest, responses((status = 200, body = RegisterResponse)))]
pub async fn register(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<RegisterRequest>,
) -> Result<Json<RegisterResponse>, ApiError> {
    let resp = state
        .auth_service
        .register(req, make_ctx(&headers))
        .await
        .map_err(map_auth_err)?;
    Ok(Json(resp))
}

#[utoipa::path(post, path = "/api/v1/auth/login/start", tag = "auth", request_body = LoginStartRequest, responses((status = 200, body = LoginStartResponse)))]
pub async fn login_start(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<LoginStartRequest>,
) -> Result<Json<LoginStartResponse>, ApiError> {
    let resp = state
        .auth_service
        .login_start(req, make_ctx(&headers))
        .await
        .map_err(map_auth_err)?;
    Ok(Json(resp))
}

#[utoipa::path(post, path = "/api/v1/auth/login/verify", tag = "auth", request_body = LoginVerifyRequest, responses((status = 200, body = LoginVerifyResponse)))]
pub async fn login_verify(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<LoginVerifyRequest>,
) -> Result<Json<LoginVerifyResponse>, ApiError> {
    let resp = state
        .auth_service
        .login_verify(req, make_ctx(&headers))
        .await
        .map_err(map_auth_err)?;
    Ok(Json(resp))
}

#[utoipa::path(post, path = "/api/v1/auth/refresh", tag = "auth", request_body = RefreshRequest, responses((status = 200, body = RefreshResponse)))]
pub async fn refresh(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<RefreshRequest>,
) -> Result<Json<RefreshResponse>, ApiError> {
    let resp = state
        .auth_service
        .refresh(req, make_ctx(&headers))
        .await
        .map_err(map_auth_err)?;
    Ok(Json(resp))
}

#[utoipa::path(post, path = "/api/v1/auth/password/forgot/email-code", tag = "auth", request_body = ForgotPasswordEmailCodeRequest, responses((status = 200, body = MessageResponse)))]
pub async fn send_forgot_password_email_code(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<ForgotPasswordEmailCodeRequest>,
) -> Result<Json<MessageResponse>, ApiError> {
    let resp = state
        .auth_service
        .send_forgot_password_email_code(req, make_ctx(&headers))
        .await
        .map_err(map_auth_err)?;
    Ok(Json(resp))
}

#[utoipa::path(post, path = "/api/v1/auth/password/reset", tag = "auth", request_body = ResetPasswordRequest, responses((status = 200, body = MessageResponse)))]
pub async fn reset_password(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<ResetPasswordRequest>,
) -> Result<Json<MessageResponse>, ApiError> {
    let resp = state
        .auth_service
        .reset_password(req, make_ctx(&headers))
        .await
        .map_err(map_auth_err)?;
    Ok(Json(resp))
}

#[utoipa::path(get, path = "/api/v1/auth/me", tag = "auth", security(("bearerAuth" = [])), responses((status = 200, body = UserPublicInfo)))]
pub async fn me(
    State(state): State<AppState>,
    AuthenticatedUser(user): AuthenticatedUser,
) -> Result<Json<UserPublicInfo>, ApiError> {
    let resp = state.auth_service.me(&user).await.map_err(map_auth_err)?;
    Ok(Json(resp))
}

#[utoipa::path(post, path = "/api/v1/auth/logout", tag = "auth", security(("bearerAuth" = [])), request_body = app_auth::LogoutRequest, responses((status = 200, body = MessageResponse)))]
pub async fn logout(
    State(state): State<AppState>,
    headers: HeaderMap,
    AuthenticatedUser(user): AuthenticatedUser,
    Json(req): Json<app_auth::LogoutRequest>,
) -> Result<Json<MessageResponse>, ApiError> {
    let resp = state
        .auth_service
        .logout(&user, req, make_ctx(&headers), user.exp)
        .await
        .map_err(map_auth_err)?;
    Ok(Json(resp))
}

#[utoipa::path(post, path = "/api/v1/auth/password/change/email-code", tag = "auth", security(("bearerAuth" = [])), responses((status = 200, body = MessageResponse)))]
pub async fn send_change_password_email_code(
    State(state): State<AppState>,
    headers: HeaderMap,
    AuthenticatedUser(user): AuthenticatedUser,
) -> Result<Json<MessageResponse>, ApiError> {
    let resp = state
        .auth_service
        .send_change_password_email_code(&user, make_ctx(&headers))
        .await
        .map_err(map_auth_err)?;
    Ok(Json(resp))
}

#[utoipa::path(post, path = "/api/v1/auth/password/change", tag = "auth", security(("bearerAuth" = [])), request_body = ChangePasswordRequest, responses((status = 200, body = MessageResponse)))]
pub async fn change_password(
    State(state): State<AppState>,
    headers: HeaderMap,
    AuthenticatedUser(user): AuthenticatedUser,
    Json(req): Json<ChangePasswordRequest>,
) -> Result<Json<MessageResponse>, ApiError> {
    let resp = state
        .auth_service
        .change_password(&user, req, make_ctx(&headers))
        .await
        .map_err(map_auth_err)?;
    Ok(Json(resp))
}

#[utoipa::path(get, path = "/api/v1/auth/audit-logs", tag = "auth", security(("bearerAuth" = [])), responses((status = 200, body = [app_auth::AuthAuditLogItem])))]
pub async fn my_auth_audit_logs(
    State(state): State<AppState>,
    AuthenticatedUser(user): AuthenticatedUser,
) -> Result<Json<Vec<app_auth::AuthAuditLogItem>>, ApiError> {
    let logs = state
        .auth_service
        .my_auth_audit_logs(&user)
        .await
        .map_err(map_auth_err)?;
    Ok(Json(logs))
}

#[utoipa::path(get, path = "/api/v1/admin/auth/audit-logs", tag = "auth", security(("bearerAuth" = [])), responses((status = 200, body = [app_auth::AuthAuditLogItem])))]
pub async fn admin_auth_audit_logs(
    State(state): State<AppState>,
    AdminUser(user): AdminUser,
) -> Result<Json<Vec<app_auth::AuthAuditLogItem>>, ApiError> {
    let logs = state
        .auth_service
        .admin_auth_audit_logs(&user)
        .await
        .map_err(map_auth_err)?;
    Ok(Json(logs))
}
