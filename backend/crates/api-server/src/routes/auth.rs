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

// 获取图片验证码（captcha_id + image_base64）
// 所有需要图形验证码前先调（注册发码、登录 start、忘记密码发码等）
#[utoipa::path(
    get,
    path = "/api/v1/auth/captcha",
    tag = "auth",
    summary = "获取图片验证码",
    description = "返回 captcha_id 和 base64 图片。用于注册发码、登录 start、忘记密码发码等需要图形验证码的前置步骤。",
    responses((status = 200, body = app_auth::CaptchaResponse))
)]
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

// 给注册邮箱发送验证码
#[utoipa::path(
    post,
    path = "/api/v1/auth/register/email-code",
    tag = "auth",
    summary = "发送注册邮箱验证码",
    description = "校验用户名、邮箱及图片验证码后，发送注册邮箱验证码。用于注册流程第一步，验证码有时效与发送频率限制。",
    request_body = RegisterEmailCodeRequest,
    responses((status = 200, body = EmailCodeResponse))
)]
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

// 完成注册（创建用户+凭据）
#[utoipa::path(
    post,
    path = "/api/v1/auth/register",
    tag = "auth",
    summary = "完成用户注册",
    description = "使用邮箱验证码创建用户和凭据。注册成功后不会自动登录，不返回 access/refresh token，前端需要引导用户走登录流程。",
    request_body = RegisterRequest,
    responses((status = 200, body = RegisterResponse))
)]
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

// 登录第一步：验账号密码+图片验证码，发送登录邮箱验证码并返回 challenge_id
#[utoipa::path(
    post,
    path = "/api/v1/auth/login/start",
    tag = "auth",
    summary = "登录第一步：账号密码校验并发登录邮箱码（用户名或者邮箱账号均可）",
    description = "校验 account + password + captcha 后，发送登录邮箱验证码并返回 challenge_id。该 challenge_id 仅用于后续 login/verify，且有有效期。",
    request_body = LoginStartRequest,
    responses((status = 200, body = LoginStartResponse))
)]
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

// 登录第二步：提交 challenge_id + email_code，签发 access/refresh token
#[utoipa::path(
    post,
    path = "/api/v1/auth/login/verify",
    tag = "auth",
    summary = "登录第二步：提交 challenge 验证码签发令牌",
    description = "提交 challenge_id + email_code。验证通过后签发 access_token 与 refresh_token，并返回用户信息和推荐跳转路径。",
    request_body = LoginVerifyRequest,
    responses((status = 200, body = LoginVerifyResponse))
)]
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

// 用 refresh token 换新 token（通常含轮换）
// access token 临近过期或已过期时需要调用此接口
#[utoipa::path(
    post,
    path = "/api/v1/auth/refresh",
    tag = "auth",
    summary = "刷新访问令牌",
    description = "使用 refresh_token 换发新的 access_token（并进行 refresh token 轮换）。旧 refresh_token 会失效，前端应立即覆盖本地保存的 refresh_token。",
    request_body = RefreshRequest,
    responses((status = 200, body = RefreshResponse))
)]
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

// 忘记密码场景发送邮箱验证码
#[utoipa::path(
    post,
    path = "/api/v1/auth/password/forgot/email-code",
    tag = "auth",
    summary = "发送忘记密码邮箱验证码",
    description = "未登录找回密码入口。校验账号与图片验证码后发送邮箱验证码，用于后续 password/reset。",
    request_body = ForgotPasswordEmailCodeRequest,
    responses((status = 200, body = MessageResponse))
)]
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

// 忘记密码重置（拿到 forgot 验证码后）
#[utoipa::path(
    post,
    path = "/api/v1/auth/password/reset",
    tag = "auth",
    summary = "重置密码（忘记密码场景）",
    description = "使用忘记密码邮箱验证码重置密码。成功后旧会话/令牌会被撤销，前端应要求用户重新登录。",
    request_body = ResetPasswordRequest,
    responses((status = 200, body = MessageResponse))
)]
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

// 返回当前登录用户信息
#[utoipa::path(
    get,
    path = "/api/v1/auth/me",
    tag = "auth",
    summary = "获取当前登录用户信息",
    description = "需 Bearer Token。用于前端应用启动时恢复登录态和角色信息。",
    security(("bearerAuth" = [])),
    responses((status = 200, body = UserPublicInfo))
)]
pub async fn me(
    State(state): State<AppState>,
    AuthenticatedUser(user): AuthenticatedUser,
) -> Result<Json<UserPublicInfo>, ApiError> {
    let resp = state.auth_service.me(&user).await.map_err(map_auth_err)?;
    Ok(Json(resp))
}

// 登出（含 access token 黑名单、refresh token 撤销）
#[utoipa::path(
    post,
    path = "/api/v1/auth/logout",
    tag = "auth",
    summary = "用户登出",
    description = "需 Bearer Token。服务端会将当前 access token 加入黑名单，并撤销传入的 refresh_token，防止已签发令牌继续使用。",
    security(("bearerAuth" = [])),
    request_body = app_auth::LogoutRequest,
    responses((status = 200, body = MessageResponse))
)]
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

// 已登录改密前发送邮箱验证码
#[utoipa::path(
    post,
    path = "/api/v1/auth/password/change/email-code",
    tag = "auth",
    summary = "发送改密邮箱验证码（已登录）",
    description = "需 Bearer Token。用于已登录用户修改密码前的二次校验步骤。",
    security(("bearerAuth" = [])),
    responses((status = 200, body = MessageResponse))
)]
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

// 已登录改密提交（拿到改密验证码后）
#[utoipa::path(
    post,
    path = "/api/v1/auth/password/change",
    tag = "auth",
    summary = "修改密码（已登录）",
    description = "需 Bearer Token。提交当前密码、新密码和邮箱验证码。修改成功后旧会话/令牌会被撤销，前端应要求重新登录。",
    security(("bearerAuth" = [])),
    request_body = ChangePasswordRequest,
    responses((status = 200, body = MessageResponse))
)]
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

// 查看“我自己的”认证审计记录
#[utoipa::path(
    get,
    path = "/api/v1/auth/audit-logs",
    tag = "auth",
    summary = "查询当前用户认证审计日志",
    description = "需 Bearer Token。仅返回当前登录用户自己的认证事件（如登录成功/失败、登出、改密等），用于账户安全追溯。",
    security(("bearerAuth" = [])),
    responses((status = 200, body = [app_auth::AuthAuditLogItem]))
)]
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

// 管理员查看全局认证审计
#[utoipa::path(
    get,
    path = "/api/v1/admin/auth/audit-logs",
    tag = "auth",
    summary = "查询全局认证审计日志（管理员）",
    description = "需 admin 角色的 Bearer Token。返回全局认证事件，供风控与安全排查使用，普通用户无权访问。",
    security(("bearerAuth" = [])),
    responses((status = 200, body = [app_auth::AuthAuditLogItem]))
)]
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
