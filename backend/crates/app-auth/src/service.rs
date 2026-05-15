use std::sync::Arc;

use time::OffsetDateTime;
use tracing::warn;
use uuid::Uuid;

use domain_user::{EmailAddress, UserRole, UserStatus, Username};

use crate::{
    AccessTokenBlacklist, AppAuthError, AppAuthResult, AuthAuditLogItem, AuthAuditRepository,
    AuthRequestContext, AuthWorkflowTxRepository, CaptchaResponse, CaptchaVerifier,
    ChangePasswordRequest, ChangePasswordTxInput, CreateEmailCodeInput, CredentialRepository,
    CurrentUser, EmailCodePurpose, EmailCodeRepository, EmailCodeResponse,
    ForgotPasswordEmailCodeRequest, LoginChallenge, LoginChallengeStore, LoginStartRequest,
    LoginStartResponse, LoginVerifyRequest, LoginVerifyResponse, LoginVerifyTxInput, LogoutTxInput,
    Mailer, MessageResponse, NewUserRecord, PasswordHasher, PasswordResetTxInput, RateLimiter,
    RefreshRequest, RefreshResponse, RefreshRotateTxInput, RefreshTokenGenerator,
    RefreshTokenRepository, RegisterEmailCodeRequest, RegisterRequest, RegisterResponse,
    RegisterTxInput, RoleGuard, TokenIssuer, UserPublicInfo, UserRepository,
    VerificationCodeGenerator,
};

#[derive(Clone)]
pub struct AuthService {
    pub users: Arc<dyn UserRepository>,
    pub credentials: Arc<dyn CredentialRepository>,
    pub email_codes: Arc<dyn EmailCodeRepository>,
    pub refresh_tokens: Arc<dyn RefreshTokenRepository>,
    pub audits: Arc<dyn AuthAuditRepository>,
    pub hasher: Arc<dyn PasswordHasher>,
    pub token_issuer: Arc<dyn TokenIssuer>,
    pub refresh_generator: Arc<dyn RefreshTokenGenerator>,
    pub code_generator: Arc<dyn VerificationCodeGenerator>,
    pub mailer: Arc<dyn Mailer>,
    pub captcha: Arc<dyn CaptchaVerifier>,
    pub rate_limiter: Arc<dyn RateLimiter>,
    pub blacklist: Arc<dyn AccessTokenBlacklist>,
    pub login_challenges: Arc<dyn LoginChallengeStore>,
    pub role_guard: Arc<dyn RoleGuard>,
    pub tx_flows: Arc<dyn AuthWorkflowTxRepository>,
    pub email_code_ttl_seconds: u64,
    pub email_code_length: usize,
    pub email_code_max_attempts: u64,
    pub login_challenge_ttl_seconds: u64,
    pub access_token_ttl_seconds: u64,
    pub refresh_token_ttl_seconds: u64,
    pub password_min_length: u64,
    pub password_max_length: u64,
    pub login_fail_max_attempts: u64,
    pub login_fail_window_seconds: u64,
    pub email_code_send_interval_seconds: u64,
    pub email_code_daily_limit: u64,
}

impl AuthService {
    async fn append_audit_best_effort(
        &self,
        user_id: Option<Uuid>,
        event_type: &str,
        success: bool,
        ctx: &AuthRequestContext,
        failure_code: Option<&str>,
        failure_message: Option<&str>,
        metadata: Option<serde_json::Value>,
    ) {
        if let Err(err) = self
            .audits
            .append_event(
                user_id,
                event_type,
                success,
                ctx,
                failure_code,
                failure_message,
                metadata,
            )
            .await
        {
            warn!(error = %err, event_type, "append audit failed");
        }
    }

    fn ensure_password_policy(&self, password: &str) -> AppAuthResult<()> {
        let len = password.chars().count() as u64;
        if len < self.password_min_length {
            return Err(AppAuthError::InvalidInput(format!(
                "password too short: min {}",
                self.password_min_length
            )));
        }
        if len > self.password_max_length {
            return Err(AppAuthError::InvalidInput(format!(
                "password too long: max {}",
                self.password_max_length
            )));
        }
        Ok(())
    }

    fn ensure_user_active(&self, status: &str) -> AppAuthResult<()> {
        let parsed = status
            .parse::<UserStatus>()
            .map_err(|_| AppAuthError::InvalidCredentials)?;
        if parsed == UserStatus::Active {
            Ok(())
        } else {
            Err(AppAuthError::InvalidCredentials)
        }
    }

    pub async fn create_captcha(&self) -> AppAuthResult<CaptchaResponse> {
        let captcha = self.captcha.create_captcha().await?;
        let ctx = AuthRequestContext {
            ip_address: None,
            user_agent: None,
            request_id: None,
        };
        self.append_audit_best_effort(
            None,
            "captcha_created",
            true,
            &ctx,
            None,
            None,
            Some(serde_json::json!({"captcha_id": captcha.captcha_id})),
        )
        .await;
        Ok(captcha)
    }

    pub async fn send_register_email_code(
        &self,
        req: RegisterEmailCodeRequest,
        ctx: AuthRequestContext,
    ) -> AppAuthResult<EmailCodeResponse> {
        self.rate_limiter
            .check_and_increment(
                &format!("auth:rate_limit:register_email_code:{}", req.email),
                1,
                self.email_code_send_interval_seconds,
            )
            .await?;
        self.rate_limiter
            .check_and_increment(
                &format!("auth:rate_limit:register_email_code_daily:{}", req.email),
                self.email_code_daily_limit,
                86_400,
            )
            .await?;

        self.captcha
            .verify_captcha(req.captcha_id, &req.captcha_answer)
            .await?;
        self.append_audit_best_effort(
            None,
            "captcha_verified",
            true,
            &ctx,
            None,
            None,
            Some(serde_json::json!({"scene":"register_email_code"})),
        )
        .await;

        let username = Username::parse(&req.username)
            .map_err(|e| AppAuthError::InvalidInput(e.to_string()))?;
        let email = EmailAddress::parse(&req.email)
            .map_err(|e| AppAuthError::InvalidInput(e.to_string()))?;

        if self.users.exists_username(username.as_str()).await? {
            return Err(AppAuthError::UsernameAlreadyRegistered);
        }
        if self
            .users
            .exists_email_normalized(email.normalized())
            .await?
        {
            return Err(AppAuthError::EmailAlreadyRegistered);
        }

        let code = self
            .code_generator
            .generate_code(self.email_code_length)
            .await?;
        let code_hash = self
            .code_generator
            .hash_code(EmailCodePurpose::Register, &code, email.normalized())
            .await?;

        let expires_at =
            OffsetDateTime::now_utc() + time::Duration::seconds(self.email_code_ttl_seconds as i64);
        self.email_codes
            .create_email_code(CreateEmailCodeInput {
                purpose: EmailCodePurpose::Register,
                user_id: None,
                email_normalized: email.normalized().to_string(),
                email_masked: email.masked(),
                code_hash,
                challenge_id: None,
                max_attempts: self.email_code_max_attempts,
                expires_at,
                context: ctx.clone(),
            })
            .await?;

        self.mailer
            .send_template_email(
                &req.email,
                "register_code",
                serde_json::json!({
                    "display_name": req.username,
                    "code": code,
                    "expires_in_minutes": self.email_code_ttl_seconds / 60
                }),
            )
            .await?;

        self.audits
            .append_event(
                None,
                "register_email_code_sent",
                true,
                &ctx,
                None,
                None,
                Some(serde_json::json!({"email_masked": email.masked()})),
            )
            .await?;

        Ok(EmailCodeResponse {
            message: "验证码已发送到绑定邮箱".to_string(),
            expires_in: self.email_code_ttl_seconds,
        })
    }

    pub async fn register(
        &self,
        req: RegisterRequest,
        ctx: AuthRequestContext,
    ) -> AppAuthResult<RegisterResponse> {
        self.ensure_password_policy(&req.password)?;
        let username = Username::parse(&req.username)
            .map_err(|e| AppAuthError::InvalidInput(e.to_string()))?;
        let email = EmailAddress::parse(&req.email)
            .map_err(|e| AppAuthError::InvalidInput(e.to_string()))?;

        if !matches!(req.role, UserRole::Buyer) {
            return Err(AppAuthError::PermissionDenied);
        }

        if self.users.exists_username(username.as_str()).await? {
            return Err(AppAuthError::UsernameAlreadyRegistered);
        }
        if self
            .users
            .exists_email_normalized(email.normalized())
            .await?
        {
            return Err(AppAuthError::EmailAlreadyRegistered);
        }

        let password_hash = self.hasher.hash_password(&req.password).await?;
        let email_code_hash = self
            .code_generator
            .hash_code(
                EmailCodePurpose::Register,
                &req.email_code,
                email.normalized(),
            )
            .await?;

        let register_result = self
            .tx_flows
            .register_tx(RegisterTxInput {
                new_user: NewUserRecord {
                    username: username.to_string(),
                    email: req.email.clone(),
                    email_normalized: email.normalized().to_string(),
                    display_name: req.display_name,
                    role: req.role,
                    email_verified_at: OffsetDateTime::now_utc(),
                },
                password_hash,
                email_code_hash,
                context: ctx.clone(),
            })
            .await;

        let user = match register_result {
            Ok(user) => user,
            Err(err) => {
                self.append_audit_best_effort(
                    None,
                    "register_failed",
                    false,
                    &ctx,
                    Some("register_failed"),
                    Some(&err.to_string()),
                    Some(serde_json::json!({"username": req.username})),
                )
                .await;
                return Err(err);
            }
        };

        Ok(RegisterResponse {
            message: "注册成功，请登录".to_string(),
            user: UserPublicInfo {
                id: user.id,
                username: user.username,
                email: user.email,
                role: user.role,
            },
        })
    }

    pub async fn login_start(
        &self,
        req: LoginStartRequest,
        ctx: AuthRequestContext,
    ) -> AppAuthResult<LoginStartResponse> {
        let login_fail_key = format!("auth:rate_limit:login:{}", req.account);
        let result: AppAuthResult<LoginStartResponse> = async {
            self.captcha
                .verify_captcha(req.captcha_id, &req.captcha_answer)
                .await?;
            self.append_audit_best_effort(
                None,
                "captcha_verified",
                true,
                &ctx,
                None,
                None,
                Some(serde_json::json!({"scene":"login_start"})),
            )
            .await;

            let user = match self.users.find_by_account(&req.account).await? {
                Some(user) => user,
                None => {
                    self.rate_limiter
                        .check_and_increment(
                            &login_fail_key,
                            self.login_fail_max_attempts,
                            self.login_fail_window_seconds,
                        )
                        .await?;
                    return Err(AppAuthError::InvalidCredentials);
                }
            };
            if self.ensure_user_active(&user.status).is_err() {
                self.rate_limiter
                    .check_and_increment(
                        &login_fail_key,
                        self.login_fail_max_attempts,
                        self.login_fail_window_seconds,
                    )
                    .await?;
                return Err(AppAuthError::InvalidCredentials);
            }

            let hash = self
                .credentials
                .get_password_hash(user.id)
                .await?
                .ok_or(AppAuthError::InvalidCredentials)?;

            if !self.hasher.verify_password(&req.password, &hash).await? {
                self.rate_limiter
                    .check_and_increment(
                        &login_fail_key,
                        self.login_fail_max_attempts,
                        self.login_fail_window_seconds,
                    )
                    .await?;
                return Err(AppAuthError::InvalidCredentials);
            }
            self.rate_limiter.reset(&login_fail_key).await?;
            self.append_audit_best_effort(
                Some(user.id),
                "login_password_verified",
                true,
                &ctx,
                None,
                None,
                None,
            )
            .await;

            let challenge_id = Uuid::now_v7();
            let challenge = LoginChallenge {
                challenge_id,
                user_id: user.id,
                email_normalized: user.email_normalized,
                email_masked: mask_email(&user.email),
                role: user.role,
            };

            self.login_challenges
                .put(challenge.clone(), self.login_challenge_ttl_seconds)
                .await?;

            let code = self
                .code_generator
                .generate_code(self.email_code_length)
                .await?;
            let code_hash = self
                .code_generator
                .hash_code(EmailCodePurpose::Login, &code, &challenge.email_normalized)
                .await?;
            let expires_at = OffsetDateTime::now_utc()
                + time::Duration::seconds(self.email_code_ttl_seconds as i64);

            self.email_codes
                .create_email_code(CreateEmailCodeInput {
                    purpose: EmailCodePurpose::Login,
                    user_id: Some(user.id),
                    email_normalized: challenge.email_normalized.clone(),
                    email_masked: challenge.email_masked.clone(),
                    code_hash,
                    challenge_id: Some(challenge_id),
                    max_attempts: self.email_code_max_attempts,
                    expires_at,
                    context: ctx.clone(),
                })
                .await?;

            self.mailer
                .send_template_email(
                    &user.email,
                    "login_code",
                    serde_json::json!({
                        "display_name": user.display_name,
                        "code": code,
                        "expires_in_minutes": self.email_code_ttl_seconds / 60
                    }),
                )
                .await?;

            self.audits
                .append_event(
                    Some(user.id),
                    "login_email_code_sent",
                    true,
                    &ctx,
                    None,
                    None,
                    Some(serde_json::json!({"challenge_id": challenge_id})),
                )
                .await?;

            Ok(LoginStartResponse {
                challenge_id,
                email_masked: challenge.email_masked,
                expires_in: self.login_challenge_ttl_seconds,
            })
        }
        .await;

        match result {
            Ok(resp) => Ok(resp),
            Err(err) => {
                self.append_audit_best_effort(
                    None,
                    "login_failed",
                    false,
                    &ctx,
                    Some("login_start_failed"),
                    Some(&err.to_string()),
                    Some(serde_json::json!({"account": req.account})),
                )
                .await;
                Err(err)
            }
        }
    }

    pub async fn login_verify(
        &self,
        req: LoginVerifyRequest,
        ctx: AuthRequestContext,
    ) -> AppAuthResult<LoginVerifyResponse> {
        let result: AppAuthResult<LoginVerifyResponse> = async {
            let challenge = self
                .login_challenges
                .get(req.challenge_id)
                .await?
                .ok_or(AppAuthError::InvalidEmailCode)?;

            let code_hash = self
                .code_generator
                .hash_code(
                    EmailCodePurpose::Login,
                    &req.email_code,
                    &challenge.email_normalized,
                )
                .await?;

            let user = self
                .users
                .find_by_id(challenge.user_id)
                .await?
                .ok_or(AppAuthError::NotFound)?;
            self.ensure_user_active(&user.status)?;

            let session_id = Uuid::now_v7();
            let jti = Uuid::now_v7();
            let refresh_token = self.refresh_generator.generate_refresh_token().await?;
            let refresh_hash = self
                .refresh_generator
                .hash_refresh_token(&refresh_token)
                .await?;
            let refresh_expires = OffsetDateTime::now_utc()
                + time::Duration::seconds(self.refresh_token_ttl_seconds as i64);

            self.tx_flows
                .login_verify_tx(LoginVerifyTxInput {
                    user_id: user.id,
                    email_normalized: challenge.email_normalized.clone(),
                    challenge_id: req.challenge_id,
                    email_code_hash: code_hash,
                    session_id,
                    refresh_token_hash: refresh_hash,
                    refresh_expires_at: refresh_expires,
                    last_login_at: OffsetDateTime::now_utc(),
                    jti,
                    context: ctx.clone(),
                })
                .await?;

            let (access_token, exp_ts) = self
                .token_issuer
                .issue_access_token(
                    user.id,
                    &user.username,
                    &user.role.to_string(),
                    session_id,
                    jti,
                    &user.status,
                    user.email_verified_at.is_some(),
                )
                .await?;

            self.login_challenges.consume(req.challenge_id).await?;

            Ok(LoginVerifyResponse {
                access_token,
                refresh_token,
                token_type: "Bearer".to_string(),
                expires_in: (exp_ts - OffsetDateTime::now_utc().unix_timestamp()).max(0) as u64,
                user: UserPublicInfo {
                    id: user.id,
                    username: user.username,
                    email: user.email,
                    role: user.role,
                },
                dashboard: crate::DashboardInfo {
                    role: user.role,
                    redirect_path: match user.role {
                        UserRole::Buyer => "/buyer".to_string(),
                        UserRole::Seller => "/seller".to_string(),
                        UserRole::Admin => "/admin".to_string(),
                    },
                },
            })
        }
        .await;

        match result {
            Ok(resp) => Ok(resp),
            Err(err) => {
                self.append_audit_best_effort(
                    None,
                    "login_failed",
                    false,
                    &ctx,
                    Some("login_verify_failed"),
                    Some(&err.to_string()),
                    Some(serde_json::json!({"challenge_id": req.challenge_id})),
                )
                .await;
                Err(err)
            }
        }
    }

    pub async fn refresh(
        &self,
        req: RefreshRequest,
        ctx: AuthRequestContext,
    ) -> AppAuthResult<RefreshResponse> {
        let result: AppAuthResult<RefreshResponse> = async {
            let hash = self
                .refresh_generator
                .hash_refresh_token(&req.refresh_token)
                .await?;
            let stored = self
                .refresh_tokens
                .find_by_token_hash(&hash)
                .await?
                .ok_or(AppAuthError::InvalidCredentials)?;

            if stored.revoked_at.is_some() || stored.expires_at <= OffsetDateTime::now_utc() {
                return Err(AppAuthError::InvalidCredentials);
            }

            let user = self
                .users
                .find_by_id(stored.user_id)
                .await?
                .ok_or(AppAuthError::NotFound)?;
            self.ensure_user_active(&user.status)?;

            let new_token = self.refresh_generator.generate_refresh_token().await?;
            let new_hash = self
                .refresh_generator
                .hash_refresh_token(&new_token)
                .await?;
            let expires = OffsetDateTime::now_utc()
                + time::Duration::seconds(self.refresh_token_ttl_seconds as i64);
            let jti = Uuid::now_v7();

            self.tx_flows
                .refresh_rotate_tx(RefreshRotateTxInput {
                    user_id: stored.user_id,
                    old_token_id: stored.id,
                    session_id: stored.session_id,
                    new_refresh_token_hash: new_hash,
                    refresh_expires_at: expires,
                    jti,
                    context: ctx.clone(),
                })
                .await?;

            let (access_token, exp_ts) = self
                .token_issuer
                .issue_access_token(
                    user.id,
                    &user.username,
                    &user.role.to_string(),
                    stored.session_id,
                    jti,
                    &user.status,
                    user.email_verified_at.is_some(),
                )
                .await?;

            Ok(RefreshResponse {
                access_token,
                refresh_token: new_token,
                token_type: "Bearer".to_string(),
                expires_in: (exp_ts - OffsetDateTime::now_utc().unix_timestamp()).max(0) as u64,
            })
        }
        .await;

        match result {
            Ok(resp) => Ok(resp),
            Err(err) => {
                self.append_audit_best_effort(
                    None,
                    "refresh_failed",
                    false,
                    &ctx,
                    Some("refresh_failed"),
                    Some(&err.to_string()),
                    None,
                )
                .await;
                Err(err)
            }
        }
    }

    pub async fn logout(
        &self,
        current_user: &CurrentUser,
        req: crate::LogoutRequest,
        ctx: AuthRequestContext,
        access_exp_ts: i64,
    ) -> AppAuthResult<MessageResponse> {
        let result: AppAuthResult<MessageResponse> = async {
            let ttl = (access_exp_ts - OffsetDateTime::now_utc().unix_timestamp()).max(0) as u64;
            self.blacklist
                .add_to_blacklist(current_user.jti, ttl)
                .await?;

            self.append_audit_best_effort(
                Some(current_user.user_id),
                "access_token_blacklisted",
                true,
                &ctx,
                None,
                None,
                Some(serde_json::json!({"jti": current_user.jti})),
            )
            .await;

            let hash = self
                .refresh_generator
                .hash_refresh_token(&req.refresh_token)
                .await?;

            self.tx_flows
                .logout_tx(LogoutTxInput {
                    user_id: current_user.user_id,
                    refresh_token_hash: hash,
                    access_token_jti: current_user.jti,
                    context: ctx.clone(),
                })
                .await?;

            Ok(MessageResponse {
                message: "已登出".to_string(),
            })
        }
        .await;

        match result {
            Ok(resp) => Ok(resp),
            Err(err) => {
                self.append_audit_best_effort(
                    Some(current_user.user_id),
                    "logout_failed",
                    false,
                    &ctx,
                    Some("logout_failed"),
                    Some(&err.to_string()),
                    Some(serde_json::json!({"jti": current_user.jti})),
                )
                .await;
                Err(err)
            }
        }
    }

    pub async fn me(&self, current_user: &CurrentUser) -> AppAuthResult<UserPublicInfo> {
        let user = self
            .users
            .find_by_id(current_user.user_id)
            .await?
            .ok_or(AppAuthError::NotFound)?;
        self.ensure_user_active(&user.status)?;

        Ok(UserPublicInfo {
            id: user.id,
            username: user.username,
            email: user.email,
            role: user.role,
        })
    }

    pub async fn send_forgot_password_email_code(
        &self,
        req: ForgotPasswordEmailCodeRequest,
        ctx: AuthRequestContext,
    ) -> AppAuthResult<MessageResponse> {
        self.rate_limiter
            .check_and_increment(
                &format!("auth:rate_limit:forgot_email_code:{}", req.account),
                1,
                self.email_code_send_interval_seconds,
            )
            .await?;
        self.rate_limiter
            .check_and_increment(
                &format!("auth:rate_limit:forgot_email_code_daily:{}", req.account),
                self.email_code_daily_limit,
                86_400,
            )
            .await?;

        if let Err(err) = self
            .captcha
            .verify_captcha(req.captcha_id, &req.captcha_answer)
            .await
        {
            warn!(error = %err, "captcha verify failed on forgot password");
            return Err(err);
        }
        self.append_audit_best_effort(
            None,
            "captcha_verified",
            true,
            &ctx,
            None,
            None,
            Some(serde_json::json!({"scene":"forgot_password_email_code"})),
        )
        .await;

        let user = match self.users.find_by_account(&req.account).await? {
            Some(user) => user,
            None => {
                // Return success to prevent account enumeration.
                return Ok(MessageResponse {
                    message: "如果该账号已注册，验证码已发送".to_string(),
                });
            }
        };

        let code = self
            .code_generator
            .generate_code(self.email_code_length)
            .await?;
        let code_hash = self
            .code_generator
            .hash_code(
                EmailCodePurpose::ForgotPassword,
                &code,
                &user.email_normalized,
            )
            .await?;
        let expires_at =
            OffsetDateTime::now_utc() + time::Duration::seconds(self.email_code_ttl_seconds as i64);

        self.email_codes
            .create_email_code(CreateEmailCodeInput {
                purpose: EmailCodePurpose::ForgotPassword,
                user_id: Some(user.id),
                email_normalized: user.email_normalized.clone(),
                email_masked: mask_email(&user.email),
                code_hash,
                challenge_id: None,
                max_attempts: self.email_code_max_attempts,
                expires_at,
                context: ctx.clone(),
            })
            .await?;

        self.mailer
            .send_template_email(
                &user.email,
                "password_reset",
                serde_json::json!({
                    "display_name": user.display_name,
                    "code": code,
                    "expires_in_minutes": self.email_code_ttl_seconds / 60
                }),
            )
            .await?;

        self.audits
            .append_event(
                Some(user.id),
                "forgot_password_code_sent",
                true,
                &ctx,
                None,
                None,
                None,
            )
            .await?;

        Ok(MessageResponse {
            message: "密码重置验证码已发送到绑定邮箱".to_string(),
        })
    }

    pub async fn reset_password(
        &self,
        req: crate::ResetPasswordRequest,
        ctx: AuthRequestContext,
    ) -> AppAuthResult<MessageResponse> {
        self.ensure_password_policy(&req.new_password)?;
        let result: AppAuthResult<MessageResponse> = async {
            let user = self
                .users
                .find_by_account(&req.account)
                .await?
                .ok_or(AppAuthError::InvalidCredentials)?;
            self.ensure_user_active(&user.status)?;

            let code_hash = self
                .code_generator
                .hash_code(
                    EmailCodePurpose::ForgotPassword,
                    &req.email_code,
                    &user.email_normalized,
                )
                .await?;
            let new_hash = self.hasher.hash_password(&req.new_password).await?;

            self.tx_flows
                .reset_password_tx(PasswordResetTxInput {
                    user_id: user.id,
                    email_normalized: user.email_normalized,
                    email_code_hash: code_hash,
                    new_password_hash: new_hash,
                    context: ctx.clone(),
                })
                .await?;

            Ok(MessageResponse {
                message: "密码重置成功".to_string(),
            })
        }
        .await;

        match result {
            Ok(resp) => Ok(resp),
            Err(err) => {
                self.append_audit_best_effort(
                    None,
                    "reset_password_failed",
                    false,
                    &ctx,
                    Some("reset_password_failed"),
                    Some(&err.to_string()),
                    Some(serde_json::json!({"account": req.account})),
                )
                .await;
                Err(err)
            }
        }
    }

    pub async fn send_change_password_email_code(
        &self,
        current_user: &CurrentUser,
        ctx: AuthRequestContext,
    ) -> AppAuthResult<MessageResponse> {
        self.rate_limiter
            .check_and_increment(
                &format!(
                    "auth:rate_limit:change_password_email_code:{}",
                    current_user.user_id
                ),
                1,
                self.email_code_send_interval_seconds,
            )
            .await?;
        self.rate_limiter
            .check_and_increment(
                &format!(
                    "auth:rate_limit:change_password_email_code_daily:{}",
                    current_user.user_id
                ),
                self.email_code_daily_limit,
                86_400,
            )
            .await?;

        let user = self
            .users
            .find_by_id(current_user.user_id)
            .await?
            .ok_or(AppAuthError::NotFound)?;
        self.ensure_user_active(&user.status)?;

        let code = self
            .code_generator
            .generate_code(self.email_code_length)
            .await?;
        let code_hash = self
            .code_generator
            .hash_code(
                EmailCodePurpose::ChangePassword,
                &code,
                &user.email_normalized,
            )
            .await?;
        let expires_at =
            OffsetDateTime::now_utc() + time::Duration::seconds(self.email_code_ttl_seconds as i64);

        self.email_codes
            .create_email_code(CreateEmailCodeInput {
                purpose: EmailCodePurpose::ChangePassword,
                user_id: Some(user.id),
                email_normalized: user.email_normalized.clone(),
                email_masked: mask_email(&user.email),
                code_hash,
                challenge_id: None,
                max_attempts: self.email_code_max_attempts,
                expires_at,
                context: ctx.clone(),
            })
            .await?;

        self.mailer
            .send_template_email(
                &user.email,
                "password_change",
                serde_json::json!({
                    "display_name": user.display_name,
                    "code": code,
                    "expires_in_minutes": self.email_code_ttl_seconds / 60
                }),
            )
            .await?;

        Ok(MessageResponse {
            message: "验证码已发送到绑定邮箱".to_string(),
        })
    }

    pub async fn change_password(
        &self,
        current_user: &CurrentUser,
        req: ChangePasswordRequest,
        ctx: AuthRequestContext,
    ) -> AppAuthResult<MessageResponse> {
        self.ensure_password_policy(&req.new_password)?;
        let result: AppAuthResult<MessageResponse> = async {
            let user = self
                .users
                .find_by_id(current_user.user_id)
                .await?
                .ok_or(AppAuthError::NotFound)?;
            self.ensure_user_active(&user.status)?;

            let old_hash = self
                .credentials
                .get_password_hash(user.id)
                .await?
                .ok_or(AppAuthError::InvalidCredentials)?;
            if !self
                .hasher
                .verify_password(&req.old_password, &old_hash)
                .await?
            {
                return Err(AppAuthError::InvalidCredentials);
            }

            let code_hash = self
                .code_generator
                .hash_code(
                    EmailCodePurpose::ChangePassword,
                    &req.email_code,
                    &user.email_normalized,
                )
                .await?;
            let new_hash = self.hasher.hash_password(&req.new_password).await?;

            self.tx_flows
                .change_password_tx(ChangePasswordTxInput {
                    user_id: user.id,
                    email_normalized: user.email_normalized,
                    email_code_hash: code_hash,
                    new_password_hash: new_hash,
                    context: ctx.clone(),
                })
                .await?;

            Ok(MessageResponse {
                message: "密码修改成功".to_string(),
            })
        }
        .await;

        match result {
            Ok(resp) => Ok(resp),
            Err(err) => {
                self.append_audit_best_effort(
                    Some(current_user.user_id),
                    "change_password_failed",
                    false,
                    &ctx,
                    Some("change_password_failed"),
                    Some(&err.to_string()),
                    None,
                )
                .await;
                Err(err)
            }
        }
    }

    pub async fn my_auth_audit_logs(
        &self,
        current_user: &CurrentUser,
    ) -> AppAuthResult<Vec<AuthAuditLogItem>> {
        self.audits.list_for_user(current_user.user_id, 100).await
    }

    pub async fn admin_auth_audit_logs(
        &self,
        current_user: &CurrentUser,
    ) -> AppAuthResult<Vec<AuthAuditLogItem>> {
        self.role_guard.require_admin(current_user)?;
        self.audits.list_all(200).await
    }
}

fn mask_email(email: &str) -> String {
    let mut it = email.split('@');
    let local = it.next().unwrap_or("*");
    let domain = it.next().unwrap_or("***");
    let first = local.chars().next().unwrap_or('*');
    format!("{first}***@{domain}")
}

#[cfg(test)]
mod tests {
    use std::{
        collections::{HashMap, HashSet},
        sync::Arc,
    };

    use async_trait::async_trait;
    use tokio::sync::Mutex;
    use uuid::Uuid;

    use super::AuthService;
    use crate::{
        AccessTokenBlacklist, AccessTokenClaims, AppAuthError, AppAuthResult, AuthAuditLogItem,
        AuthAuditRepository, AuthRequestContext, AuthWorkflowTxRepository, CaptchaResponse,
        CaptchaVerifier, ChangePasswordRequest, ChangePasswordTxInput, CreateEmailCodeInput,
        CredentialRepository, CurrentUser, EmailCodePurpose, EmailCodeRepository,
        ForgotPasswordEmailCodeRequest, LoginChallenge, LoginChallengeStore, LoginStartRequest,
        LoginVerifyRequest, LoginVerifyTxInput, LogoutRequest, LogoutTxInput, Mailer,
        NewUserRecord, PasswordHasher, PasswordResetTxInput, RateLimiter, RefreshRequest,
        RefreshRotateTxInput, RefreshTokenGenerator, RefreshTokenRecord, RefreshTokenRepository,
        RegisterEmailCodeRequest, RegisterRequest, RegisterTxInput, RoleGuard, TokenIssuer,
        UserAuthRecord, UserRepository, VerificationCodeGenerator,
    };

    #[derive(Clone, Default)]
    struct MemBackend {
        inner: Arc<Mutex<MemState>>,
    }

    #[derive(Default)]
    struct MemState {
        users: HashMap<Uuid, UserAuthRecord>,
        usernames: HashMap<String, Uuid>,
        emails: HashMap<String, Uuid>,
        passwords: HashMap<Uuid, String>,
        email_codes: Vec<StoredEmailCode>,
        refresh_by_hash: HashMap<String, RefreshTokenRecord>,
        audits: Vec<AuthAuditLogItem>,
        challenges: HashMap<Uuid, LoginChallenge>,
        blacklist: HashSet<Uuid>,
    }

    #[derive(Clone)]
    struct StoredEmailCode {
        purpose: EmailCodePurpose,
        email_normalized: String,
        challenge_id: Option<Uuid>,
        code_hash: String,
        attempts: u64,
        max_attempts: u64,
        expires_at: time::OffsetDateTime,
        consumed: bool,
    }

    #[derive(Clone, Default)]
    struct StaticCaptcha;

    #[derive(Clone, Default)]
    struct StaticHasher;

    #[derive(Clone, Default)]
    struct StaticCodeGen;

    #[derive(Clone, Default)]
    struct StaticTokenIssuer;

    #[derive(Clone, Default)]
    struct StaticRefreshGen {
        seq: Arc<Mutex<u64>>,
    }

    #[derive(Clone, Default)]
    struct StaticMailer;

    #[derive(Clone, Default)]
    struct StaticRoleGuard;

    fn ctx() -> AuthRequestContext {
        AuthRequestContext {
            ip_address: Some("127.0.0.1".to_string()),
            user_agent: Some("tests".to_string()),
            request_id: Some("req-1".to_string()),
        }
    }

    fn service() -> AuthService {
        let backend = MemBackend::default();
        AuthService {
            users: Arc::new(backend.clone()),
            credentials: Arc::new(backend.clone()),
            email_codes: Arc::new(backend.clone()),
            refresh_tokens: Arc::new(backend.clone()),
            audits: Arc::new(backend.clone()),
            hasher: Arc::new(StaticHasher),
            token_issuer: Arc::new(StaticTokenIssuer),
            refresh_generator: Arc::new(StaticRefreshGen::default()),
            code_generator: Arc::new(StaticCodeGen),
            mailer: Arc::new(StaticMailer),
            captcha: Arc::new(StaticCaptcha),
            rate_limiter: Arc::new(backend.clone()),
            blacklist: Arc::new(backend.clone()),
            login_challenges: Arc::new(backend.clone()),
            role_guard: Arc::new(StaticRoleGuard),
            tx_flows: Arc::new(backend),
            email_code_ttl_seconds: 600,
            email_code_length: 6,
            email_code_max_attempts: 5,
            login_challenge_ttl_seconds: 300,
            access_token_ttl_seconds: 900,
            refresh_token_ttl_seconds: 3600,
            password_min_length: 8,
            password_max_length: 128,
            login_fail_max_attempts: 5,
            login_fail_window_seconds: 900,
            email_code_send_interval_seconds: 30,
            email_code_daily_limit: 20,
        }
    }

    #[async_trait]
    impl UserRepository for MemBackend {
        async fn exists_username(&self, username: &str) -> AppAuthResult<bool> {
            Ok(self.inner.lock().await.usernames.contains_key(username))
        }

        async fn exists_email_normalized(&self, email_normalized: &str) -> AppAuthResult<bool> {
            Ok(self
                .inner
                .lock()
                .await
                .emails
                .contains_key(email_normalized))
        }

        async fn create_user(&self, new_user: NewUserRecord) -> AppAuthResult<UserAuthRecord> {
            let mut guard = self.inner.lock().await;
            if guard.usernames.contains_key(&new_user.username) {
                return Err(AppAuthError::UsernameAlreadyRegistered);
            }
            if guard.emails.contains_key(&new_user.email_normalized) {
                return Err(AppAuthError::EmailAlreadyRegistered);
            }
            let id = Uuid::now_v7();
            let record = UserAuthRecord {
                id,
                username: new_user.username.clone(),
                email: new_user.email.clone(),
                email_normalized: new_user.email_normalized.clone(),
                display_name: new_user.display_name,
                role: new_user.role,
                status: "active".to_string(),
                email_verified_at: Some(new_user.email_verified_at),
            };
            guard.usernames.insert(new_user.username, id);
            guard.emails.insert(new_user.email_normalized, id);
            guard.users.insert(id, record.clone());
            Ok(record)
        }

        async fn find_by_account(&self, account: &str) -> AppAuthResult<Option<UserAuthRecord>> {
            let guard = self.inner.lock().await;
            if let Some(id) = guard.usernames.get(account) {
                return Ok(guard.users.get(id).cloned());
            }
            let email = account.to_ascii_lowercase();
            if let Some(id) = guard.emails.get(&email) {
                return Ok(guard.users.get(id).cloned());
            }
            Ok(None)
        }

        async fn find_by_id(&self, user_id: Uuid) -> AppAuthResult<Option<UserAuthRecord>> {
            Ok(self.inner.lock().await.users.get(&user_id).cloned())
        }

        async fn update_last_login_at(
            &self,
            _user_id: Uuid,
            _at: time::OffsetDateTime,
        ) -> AppAuthResult<()> {
            Ok(())
        }
    }

    #[async_trait]
    impl CredentialRepository for MemBackend {
        async fn get_password_hash(&self, user_id: Uuid) -> AppAuthResult<Option<String>> {
            Ok(self.inner.lock().await.passwords.get(&user_id).cloned())
        }

        async fn upsert_password_hash(
            &self,
            user_id: Uuid,
            password_hash: &str,
        ) -> AppAuthResult<()> {
            self.inner
                .lock()
                .await
                .passwords
                .insert(user_id, password_hash.to_string());
            Ok(())
        }
    }

    #[async_trait]
    impl EmailCodeRepository for MemBackend {
        async fn create_email_code(&self, input: CreateEmailCodeInput) -> AppAuthResult<()> {
            self.inner.lock().await.email_codes.push(StoredEmailCode {
                purpose: input.purpose,
                email_normalized: input.email_normalized,
                challenge_id: input.challenge_id,
                code_hash: input.code_hash,
                attempts: 0,
                max_attempts: input.max_attempts,
                expires_at: input.expires_at,
                consumed: false,
            });
            Ok(())
        }

        async fn verify_and_consume_email_code(
            &self,
            purpose: EmailCodePurpose,
            email_normalized: &str,
            challenge_id: Option<Uuid>,
            code_hash: &str,
        ) -> AppAuthResult<()> {
            let mut guard = self.inner.lock().await;
            let now = time::OffsetDateTime::now_utc();
            let code = guard
                .email_codes
                .iter_mut()
                .rev()
                .find(|item| {
                    item.purpose.as_str() == purpose.as_str()
                        && item.email_normalized == email_normalized
                        && item.challenge_id == challenge_id
                        && item.code_hash == code_hash
                })
                .ok_or(AppAuthError::InvalidEmailCode)?;

            if code.consumed || code.expires_at <= now {
                return Err(AppAuthError::InvalidEmailCode);
            }
            if code.attempts >= code.max_attempts {
                return Err(AppAuthError::TooManyAttempts);
            }
            code.attempts += 1;
            code.consumed = true;
            Ok(())
        }
    }

    #[async_trait]
    impl RefreshTokenRepository for MemBackend {
        async fn create_refresh_token(
            &self,
            user_id: Uuid,
            session_id: Uuid,
            token_hash: &str,
            _context: &AuthRequestContext,
            expires_at: time::OffsetDateTime,
        ) -> AppAuthResult<RefreshTokenRecord> {
            let record = RefreshTokenRecord {
                id: Uuid::now_v7(),
                user_id,
                session_id,
                token_hash: token_hash.to_string(),
                expires_at,
                revoked_at: None,
            };
            self.inner
                .lock()
                .await
                .refresh_by_hash
                .insert(token_hash.to_string(), record.clone());
            Ok(record)
        }

        async fn find_by_token_hash(
            &self,
            token_hash: &str,
        ) -> AppAuthResult<Option<RefreshTokenRecord>> {
            Ok(self
                .inner
                .lock()
                .await
                .refresh_by_hash
                .get(token_hash)
                .cloned())
        }

        async fn revoke_refresh_token(
            &self,
            token_id: Uuid,
            _reason: &str,
            _replaced_by_token_id: Option<Uuid>,
        ) -> AppAuthResult<()> {
            let mut guard = self.inner.lock().await;
            for value in guard.refresh_by_hash.values_mut() {
                if value.id == token_id {
                    value.revoked_at = Some(time::OffsetDateTime::now_utc());
                }
            }
            Ok(())
        }

        async fn revoke_all_for_user(&self, user_id: Uuid, _reason: &str) -> AppAuthResult<()> {
            let mut guard = self.inner.lock().await;
            for value in guard.refresh_by_hash.values_mut() {
                if value.user_id == user_id {
                    value.revoked_at = Some(time::OffsetDateTime::now_utc());
                }
            }
            Ok(())
        }
    }

    #[async_trait]
    impl AuthAuditRepository for MemBackend {
        async fn append_event(
            &self,
            _user_id: Option<Uuid>,
            event_type: &str,
            success: bool,
            _context: &AuthRequestContext,
            failure_code: Option<&str>,
            failure_message: Option<&str>,
            _metadata: Option<serde_json::Value>,
        ) -> AppAuthResult<()> {
            let mut guard = self.inner.lock().await;
            guard.audits.push(AuthAuditLogItem {
                id: Uuid::now_v7(),
                event_type: event_type.to_string(),
                success,
                failure_code: failure_code.map(ToOwned::to_owned),
                failure_message: failure_message.map(ToOwned::to_owned),
                request_id: Some("req-1".to_string()),
                created_at: time::OffsetDateTime::now_utc().to_string(),
            });
            Ok(())
        }

        async fn list_for_user(
            &self,
            _user_id: Uuid,
            _limit: u64,
        ) -> AppAuthResult<Vec<AuthAuditLogItem>> {
            Ok(self.inner.lock().await.audits.clone())
        }

        async fn list_all(&self, _limit: u64) -> AppAuthResult<Vec<AuthAuditLogItem>> {
            Ok(self.inner.lock().await.audits.clone())
        }
    }

    #[async_trait]
    impl AuthWorkflowTxRepository for MemBackend {
        async fn register_tx(&self, input: RegisterTxInput) -> AppAuthResult<UserAuthRecord> {
            self.verify_and_consume_email_code(
                EmailCodePurpose::Register,
                &input.new_user.email_normalized,
                None,
                &input.email_code_hash,
            )
            .await?;
            let user = self.create_user(input.new_user).await?;
            self.upsert_password_hash(user.id, &input.password_hash)
                .await?;
            self.append_event(
                Some(user.id),
                "register_succeeded",
                true,
                &input.context,
                None,
                None,
                None,
            )
            .await?;
            Ok(user)
        }

        async fn login_verify_tx(
            &self,
            input: LoginVerifyTxInput,
        ) -> AppAuthResult<RefreshTokenRecord> {
            self.verify_and_consume_email_code(
                EmailCodePurpose::Login,
                &input.email_normalized,
                Some(input.challenge_id),
                &input.email_code_hash,
            )
            .await?;
            let refresh = self
                .create_refresh_token(
                    input.user_id,
                    input.session_id,
                    &input.refresh_token_hash,
                    &input.context,
                    input.refresh_expires_at,
                )
                .await?;
            self.update_last_login_at(input.user_id, input.last_login_at)
                .await?;
            self.append_event(
                Some(input.user_id),
                "login_succeeded",
                true,
                &input.context,
                None,
                None,
                Some(serde_json::json!({"session_id": input.session_id, "jti": input.jti})),
            )
            .await?;
            Ok(refresh)
        }

        async fn refresh_rotate_tx(
            &self,
            input: RefreshRotateTxInput,
        ) -> AppAuthResult<RefreshTokenRecord> {
            let new_record = self
                .create_refresh_token(
                    input.user_id,
                    input.session_id,
                    &input.new_refresh_token_hash,
                    &input.context,
                    input.refresh_expires_at,
                )
                .await?;
            self.revoke_refresh_token(input.old_token_id, "rotated", Some(new_record.id))
                .await?;
            self.append_event(
                Some(input.user_id),
                "refresh_succeeded",
                true,
                &input.context,
                None,
                None,
                Some(serde_json::json!({"jti": input.jti})),
            )
            .await?;
            Ok(new_record)
        }

        async fn logout_tx(&self, input: LogoutTxInput) -> AppAuthResult<()> {
            if let Some(token) = self.find_by_token_hash(&input.refresh_token_hash).await? {
                self.revoke_refresh_token(token.id, "logout", None).await?;
            }
            self.append_event(
                Some(input.user_id),
                "logout_succeeded",
                true,
                &input.context,
                None,
                None,
                Some(serde_json::json!({"jti": input.access_token_jti})),
            )
            .await
        }

        async fn reset_password_tx(&self, input: PasswordResetTxInput) -> AppAuthResult<()> {
            self.verify_and_consume_email_code(
                EmailCodePurpose::ForgotPassword,
                &input.email_normalized,
                None,
                &input.email_code_hash,
            )
            .await?;
            self.upsert_password_hash(input.user_id, &input.new_password_hash)
                .await?;
            self.revoke_all_for_user(input.user_id, "password_reset")
                .await?;
            self.append_event(
                Some(input.user_id),
                "reset_password_succeeded",
                true,
                &input.context,
                None,
                None,
                None,
            )
            .await
        }

        async fn change_password_tx(&self, input: ChangePasswordTxInput) -> AppAuthResult<()> {
            self.verify_and_consume_email_code(
                EmailCodePurpose::ChangePassword,
                &input.email_normalized,
                None,
                &input.email_code_hash,
            )
            .await?;
            self.upsert_password_hash(input.user_id, &input.new_password_hash)
                .await?;
            self.revoke_all_for_user(input.user_id, "password_change")
                .await?;
            self.append_event(
                Some(input.user_id),
                "change_password_succeeded",
                true,
                &input.context,
                None,
                None,
                None,
            )
            .await
        }
    }

    #[async_trait]
    impl RateLimiter for MemBackend {
        async fn check_and_increment(
            &self,
            _key: &str,
            _max_attempts: u64,
            _ttl_seconds: u64,
        ) -> AppAuthResult<()> {
            Ok(())
        }

        async fn reset(&self, _key: &str) -> AppAuthResult<()> {
            Ok(())
        }
    }

    #[async_trait]
    impl AccessTokenBlacklist for MemBackend {
        async fn add_to_blacklist(&self, jti: Uuid, _ttl_seconds: u64) -> AppAuthResult<()> {
            self.inner.lock().await.blacklist.insert(jti);
            Ok(())
        }

        async fn is_blacklisted(&self, jti: Uuid) -> AppAuthResult<bool> {
            Ok(self.inner.lock().await.blacklist.contains(&jti))
        }
    }

    #[async_trait]
    impl LoginChallengeStore for MemBackend {
        async fn put(&self, challenge: LoginChallenge, _ttl_seconds: u64) -> AppAuthResult<()> {
            self.inner
                .lock()
                .await
                .challenges
                .insert(challenge.challenge_id, challenge);
            Ok(())
        }

        async fn get(&self, challenge_id: Uuid) -> AppAuthResult<Option<LoginChallenge>> {
            Ok(self
                .inner
                .lock()
                .await
                .challenges
                .get(&challenge_id)
                .cloned())
        }

        async fn consume(&self, challenge_id: Uuid) -> AppAuthResult<()> {
            self.inner.lock().await.challenges.remove(&challenge_id);
            Ok(())
        }
    }

    #[async_trait]
    impl CaptchaVerifier for StaticCaptcha {
        async fn create_captcha(&self) -> AppAuthResult<CaptchaResponse> {
            Ok(CaptchaResponse {
                captcha_id: Uuid::now_v7(),
                image_base64: "data:image/png;base64,AA==".to_string(),
                expires_in: 300,
            })
        }

        async fn verify_captcha(&self, _captcha_id: Uuid, answer: &str) -> AppAuthResult<()> {
            if answer == "okcaptcha" {
                Ok(())
            } else {
                Err(AppAuthError::InvalidCaptcha)
            }
        }
    }

    #[async_trait]
    impl PasswordHasher for StaticHasher {
        async fn hash_password(&self, password: &str) -> AppAuthResult<String> {
            Ok(format!("h:{password}"))
        }

        async fn verify_password(&self, password: &str, hash: &str) -> AppAuthResult<bool> {
            Ok(hash == format!("h:{password}"))
        }
    }

    #[async_trait]
    impl VerificationCodeGenerator for StaticCodeGen {
        async fn generate_code(&self, _length: usize) -> AppAuthResult<String> {
            Ok("123456".to_string())
        }

        async fn hash_code(
            &self,
            purpose: EmailCodePurpose,
            code: &str,
            context: &str,
        ) -> AppAuthResult<String> {
            Ok(format!("{}:{context}:{code}", purpose.as_str()))
        }
    }

    #[async_trait]
    impl TokenIssuer for StaticTokenIssuer {
        async fn issue_access_token(
            &self,
            user_id: Uuid,
            username: &str,
            role: &str,
            session_id: Uuid,
            jti: Uuid,
            status: &str,
            email_verified: bool,
        ) -> AppAuthResult<(String, i64)> {
            let exp = time::OffsetDateTime::now_utc().unix_timestamp() + 900;
            let ev = if email_verified { "1" } else { "0" };
            Ok((
                format!("{user_id}|{username}|{role}|{status}|{ev}|{session_id}|{jti}|{exp}"),
                exp,
            ))
        }

        async fn verify_access_token(&self, token: &str) -> AppAuthResult<AccessTokenClaims> {
            let parts: Vec<_> = token.split('|').collect();
            if parts.len() != 8 {
                return Err(AppAuthError::InvalidCredentials);
            }
            Ok(AccessTokenClaims {
                sub: Uuid::parse_str(parts[0]).map_err(|_| AppAuthError::InvalidCredentials)?,
                username: parts[1].to_string(),
                role: parts[2]
                    .parse()
                    .map_err(|_| AppAuthError::InvalidCredentials)?,
                status: parts[3].to_string(),
                email_verified: parts[4] == "1",
                sid: Uuid::parse_str(parts[5]).map_err(|_| AppAuthError::InvalidCredentials)?,
                jti: Uuid::parse_str(parts[6]).map_err(|_| AppAuthError::InvalidCredentials)?,
                exp: parts[7]
                    .parse::<i64>()
                    .map_err(|_| AppAuthError::InvalidCredentials)?,
            })
        }
    }

    #[async_trait]
    impl RefreshTokenGenerator for StaticRefreshGen {
        async fn generate_refresh_token(&self) -> AppAuthResult<String> {
            let mut guard = self.seq.lock().await;
            *guard += 1;
            Ok(format!("rt-{}", *guard))
        }

        async fn hash_refresh_token(&self, token: &str) -> AppAuthResult<String> {
            Ok(format!("rh:{token}"))
        }
    }

    #[async_trait]
    impl Mailer for StaticMailer {
        async fn send_template_email(
            &self,
            _to_email: &str,
            _template_prefix: &str,
            _context: serde_json::Value,
        ) -> AppAuthResult<()> {
            Ok(())
        }

        async fn health_check(&self) -> AppAuthResult<()> {
            Ok(())
        }
    }

    impl RoleGuard for StaticRoleGuard {
        fn require_buyer(&self, user: &CurrentUser) -> AppAuthResult<()> {
            if user.role == domain_user::UserRole::Buyer {
                Ok(())
            } else {
                Err(AppAuthError::PermissionDenied)
            }
        }

        fn require_seller(&self, user: &CurrentUser) -> AppAuthResult<()> {
            if user.role == domain_user::UserRole::Seller {
                Ok(())
            } else {
                Err(AppAuthError::PermissionDenied)
            }
        }

        fn require_admin(&self, user: &CurrentUser) -> AppAuthResult<()> {
            if user.role == domain_user::UserRole::Admin {
                Ok(())
            } else {
                Err(AppAuthError::PermissionDenied)
            }
        }
    }

    #[tokio::test]
    async fn register_full_flow() {
        let service = service();
        service
            .send_register_email_code(
                RegisterEmailCodeRequest {
                    username: "alice".to_string(),
                    email: "alice@example.com".to_string(),
                    captcha_id: Uuid::now_v7(),
                    captcha_answer: "okcaptcha".to_string(),
                },
                ctx(),
            )
            .await
            .expect("send register code should succeed");

        let resp = service
            .register(
                RegisterRequest {
                    username: "alice".to_string(),
                    email: "alice@example.com".to_string(),
                    display_name: "Alice".to_string(),
                    password: "Password123!".to_string(),
                    role: domain_user::UserRole::Buyer,
                    email_code: "123456".to_string(),
                },
                ctx(),
            )
            .await
            .expect("register should succeed");
        assert_eq!(resp.user.username, "alice");
    }

    #[tokio::test]
    async fn register_duplicate_email_fails() {
        let service = service();
        service
            .send_register_email_code(
                RegisterEmailCodeRequest {
                    username: "alice".to_string(),
                    email: "alice@example.com".to_string(),
                    captcha_id: Uuid::now_v7(),
                    captcha_answer: "okcaptcha".to_string(),
                },
                ctx(),
            )
            .await
            .expect("send register code should succeed");
        service
            .register(
                RegisterRequest {
                    username: "alice".to_string(),
                    email: "alice@example.com".to_string(),
                    display_name: "Alice".to_string(),
                    password: "Password123!".to_string(),
                    role: domain_user::UserRole::Buyer,
                    email_code: "123456".to_string(),
                },
                ctx(),
            )
            .await
            .expect("register should succeed");

        let err = service
            .send_register_email_code(
                RegisterEmailCodeRequest {
                    username: "alice2".to_string(),
                    email: "alice@example.com".to_string(),
                    captcha_id: Uuid::now_v7(),
                    captcha_answer: "okcaptcha".to_string(),
                },
                ctx(),
            )
            .await;
        assert!(matches!(err, Err(AppAuthError::EmailAlreadyRegistered)));
    }

    #[tokio::test]
    async fn login_verify_refresh_logout_flow() {
        let service = service();
        service
            .send_register_email_code(
                RegisterEmailCodeRequest {
                    username: "bob".to_string(),
                    email: "bob@example.com".to_string(),
                    captcha_id: Uuid::now_v7(),
                    captcha_answer: "okcaptcha".to_string(),
                },
                ctx(),
            )
            .await
            .expect("send register code should succeed");
        let user = service
            .register(
                RegisterRequest {
                    username: "bob".to_string(),
                    email: "bob@example.com".to_string(),
                    display_name: "Bob".to_string(),
                    password: "Password123!".to_string(),
                    role: domain_user::UserRole::Buyer,
                    email_code: "123456".to_string(),
                },
                ctx(),
            )
            .await
            .expect("register should succeed")
            .user;

        let start = service
            .login_start(
                LoginStartRequest {
                    account: "bob".to_string(),
                    password: "Password123!".to_string(),
                    captcha_id: Uuid::now_v7(),
                    captcha_answer: "okcaptcha".to_string(),
                },
                ctx(),
            )
            .await
            .expect("login start should succeed");

        let login = service
            .login_verify(
                LoginVerifyRequest {
                    challenge_id: start.challenge_id,
                    email_code: "123456".to_string(),
                },
                ctx(),
            )
            .await
            .expect("login verify should succeed");
        assert_eq!(login.user.username, "bob");

        let refreshed = service
            .refresh(
                RefreshRequest {
                    refresh_token: login.refresh_token.clone(),
                },
                ctx(),
            )
            .await
            .expect("refresh should succeed");
        assert_ne!(refreshed.refresh_token, login.refresh_token);

        let claims = service
            .token_issuer
            .verify_access_token(&login.access_token)
            .await
            .expect("claims should parse");
        let current_user = CurrentUser {
            user_id: user.id,
            username: user.username,
            role: user.role,
            session_id: claims.sid,
            jti: claims.jti,
            exp: claims.exp,
            status: claims.status,
            email_verified: claims.email_verified,
        };
        service
            .logout(
                &current_user,
                crate::LogoutRequest {
                    refresh_token: refreshed.refresh_token,
                },
                ctx(),
                claims.exp,
            )
            .await
            .expect("logout should succeed");
        let blacklisted = service
            .blacklist
            .is_blacklisted(current_user.jti)
            .await
            .expect("check blacklist should succeed");
        assert!(blacklisted);
    }

    #[tokio::test]
    async fn forgot_reset_and_change_password_flow() {
        let service = service();
        service
            .send_register_email_code(
                RegisterEmailCodeRequest {
                    username: "carol".to_string(),
                    email: "carol@example.com".to_string(),
                    captcha_id: Uuid::now_v7(),
                    captcha_answer: "okcaptcha".to_string(),
                },
                ctx(),
            )
            .await
            .expect("send register code should succeed");
        let user = service
            .register(
                RegisterRequest {
                    username: "carol".to_string(),
                    email: "carol@example.com".to_string(),
                    display_name: "Carol".to_string(),
                    password: "Password123!".to_string(),
                    role: domain_user::UserRole::Buyer,
                    email_code: "123456".to_string(),
                },
                ctx(),
            )
            .await
            .expect("register should succeed")
            .user;

        service
            .send_forgot_password_email_code(
                ForgotPasswordEmailCodeRequest {
                    account: "carol".to_string(),
                    captcha_id: Uuid::now_v7(),
                    captcha_answer: "okcaptcha".to_string(),
                },
                ctx(),
            )
            .await
            .expect("forgot password code should succeed");
        service
            .reset_password(
                crate::ResetPasswordRequest {
                    account: "carol".to_string(),
                    email_code: "123456".to_string(),
                    new_password: "Password456!".to_string(),
                },
                ctx(),
            )
            .await
            .expect("reset password should succeed");

        let current = CurrentUser {
            user_id: user.id,
            username: user.username,
            role: user.role,
            session_id: Uuid::now_v7(),
            jti: Uuid::now_v7(),
            exp: time::OffsetDateTime::now_utc().unix_timestamp() + 900,
            status: "active".to_string(),
            email_verified: true,
        };
        service
            .send_change_password_email_code(&current, ctx())
            .await
            .expect("change password email code should succeed");
        service
            .change_password(
                &current,
                ChangePasswordRequest {
                    old_password: "Password456!".to_string(),
                    new_password: "Password789!".to_string(),
                    email_code: "123456".to_string(),
                },
                ctx(),
            )
            .await
            .expect("change password should succeed");
    }

    #[tokio::test]
    async fn admin_audit_permission() {
        let service = service();
        let buyer = CurrentUser {
            user_id: Uuid::now_v7(),
            username: "buyer".to_string(),
            role: domain_user::UserRole::Buyer,
            session_id: Uuid::now_v7(),
            jti: Uuid::now_v7(),
            exp: time::OffsetDateTime::now_utc().unix_timestamp() + 600,
            status: "active".to_string(),
            email_verified: true,
        };
        let err = service.admin_auth_audit_logs(&buyer).await;
        assert!(matches!(err, Err(AppAuthError::PermissionDenied)));
    }

    #[tokio::test]
    async fn forgot_password_nonexistent_account_returns_success_to_prevent_enumeration() {
        let service = service();
        let resp = service
            .send_forgot_password_email_code(
                ForgotPasswordEmailCodeRequest {
                    account: "no_such_user".to_string(),
                    captcha_id: Uuid::now_v7(),
                    captcha_answer: "okcaptcha".to_string(),
                },
                ctx(),
            )
            .await
            .expect("should return success for nonexistent account to prevent enumeration");
        assert!(!resp.message.is_empty());
    }

    #[tokio::test]
    async fn refresh_with_revoked_token_fails() {
        let service = service();
        service
            .send_register_email_code(
                RegisterEmailCodeRequest {
                    username: "dave".to_string(),
                    email: "dave@example.com".to_string(),
                    captcha_id: Uuid::now_v7(),
                    captcha_answer: "okcaptcha".to_string(),
                },
                ctx(),
            )
            .await
            .expect("send register code should succeed");
        let user = service
            .register(
                RegisterRequest {
                    username: "dave".to_string(),
                    email: "dave@example.com".to_string(),
                    display_name: "Dave".to_string(),
                    password: "Password123!".to_string(),
                    role: domain_user::UserRole::Buyer,
                    email_code: "123456".to_string(),
                },
                ctx(),
            )
            .await
            .expect("register should succeed")
            .user;

        let login = service
            .login_start(
                LoginStartRequest {
                    account: "dave".to_string(),
                    password: "Password123!".to_string(),
                    captcha_id: Uuid::now_v7(),
                    captcha_answer: "okcaptcha".to_string(),
                },
                ctx(),
            )
            .await
            .expect("login start should succeed");

        let tokens = service
            .login_verify(
                LoginVerifyRequest {
                    challenge_id: login.challenge_id,
                    email_code: "123456".to_string(),
                },
                ctx(),
            )
            .await
            .expect("login verify should succeed");

        let current = CurrentUser {
            user_id: user.id,
            username: user.username.clone(),
            role: user.role,
            session_id: Uuid::now_v7(),
            jti: Uuid::now_v7(),
            exp: time::OffsetDateTime::now_utc().unix_timestamp() + 900,
            status: "active".to_string(),
            email_verified: true,
        };

        service
            .logout(
                &current,
                LogoutRequest {
                    refresh_token: tokens.refresh_token.clone(),
                },
                ctx(),
                current.exp,
            )
            .await
            .expect("logout should succeed");

        let err = service
            .refresh(
                RefreshRequest {
                    refresh_token: tokens.refresh_token,
                },
                ctx(),
            )
            .await
            .expect_err("refresh with revoked token should fail");
        assert!(matches!(err, AppAuthError::InvalidCredentials));
    }

    #[tokio::test]
    async fn register_duplicate_username_fails() {
        let service = service();
        service
            .send_register_email_code(
                RegisterEmailCodeRequest {
                    username: "eve".to_string(),
                    email: "eve@example.com".to_string(),
                    captcha_id: Uuid::now_v7(),
                    captcha_answer: "okcaptcha".to_string(),
                },
                ctx(),
            )
            .await
            .expect("first code should succeed");

        service
            .register(
                RegisterRequest {
                    username: "eve".to_string(),
                    email: "eve@example.com".to_string(),
                    display_name: "Eve".to_string(),
                    password: "Password123!".to_string(),
                    role: domain_user::UserRole::Buyer,
                    email_code: "123456".to_string(),
                },
                ctx(),
            )
            .await
            .expect("first register should succeed");

        service
            .send_register_email_code(
                RegisterEmailCodeRequest {
                    username: "eve".to_string(),
                    email: "eve2@example.com".to_string(),
                    captcha_id: Uuid::now_v7(),
                    captcha_answer: "okcaptcha".to_string(),
                },
                ctx(),
            )
            .await
            .expect_err("duplicate username should fail email code send");
    }
}
