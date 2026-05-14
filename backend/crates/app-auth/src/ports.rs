//! 定义所有认证业务依赖的接口
//!
//! Routes → AuthService (核心) ← 接口绑定 ← 具体实现 (Postgres/Redis/External)
//!                        ↑ 依赖注入

use async_trait::async_trait;
use time::OffsetDateTime;
use uuid::Uuid;

use crate::{
    AccessTokenClaims, AppAuthResult, AuthAuditLogItem, AuthRequestContext, CurrentUser,
    EmailCodePurpose, LoginChallenge, NewUserRecord, RefreshTokenRecord, UserAuthRecord,
};

#[derive(Debug, Clone)]
pub struct CreateEmailCodeInput {
    pub purpose: EmailCodePurpose,
    pub user_id: Option<Uuid>,
    pub email_normalized: String,
    pub email_masked: String,
    pub code_hash: String,
    pub challenge_id: Option<Uuid>,
    pub max_attempts: u64,
    pub expires_at: OffsetDateTime,
    pub context: AuthRequestContext,
}

// 用户 CRUD（查重、创建、查找）
#[async_trait]
pub trait UserRepository: Send + Sync {
    async fn exists_username(&self, username: &str) -> AppAuthResult<bool>;
    async fn exists_email_normalized(&self, email_normalized: &str) -> AppAuthResult<bool>;
    async fn create_user(&self, new_user: NewUserRecord) -> AppAuthResult<UserAuthRecord>;
    async fn find_by_account(&self, account: &str) -> AppAuthResult<Option<UserAuthRecord>>;
    async fn find_by_id(&self, user_id: Uuid) -> AppAuthResult<Option<UserAuthRecord>>;
    async fn update_last_login_at(&self, user_id: Uuid, at: OffsetDateTime) -> AppAuthResult<()>;
}

// 密码哈希存取
#[async_trait]
pub trait CredentialRepository: Send + Sync {
    async fn get_password_hash(&self, user_id: Uuid) -> AppAuthResult<Option<String>>;
    async fn upsert_password_hash(&self, user_id: Uuid, password_hash: &str) -> AppAuthResult<()>;
}

// 邮箱验证码的创建和消费
#[async_trait]
pub trait EmailCodeRepository: Send + Sync {
    async fn create_email_code(&self, input: CreateEmailCodeInput) -> AppAuthResult<()>;

    async fn verify_and_consume_email_code(
        &self,
        purpose: EmailCodePurpose,
        email_normalized: &str,
        challenge_id: Option<Uuid>,
        code_hash: &str,
    ) -> AppAuthResult<()>;
}

// 刷新令牌的生命周期管理（创建/查找/撤销/全撤）
#[async_trait]
pub trait RefreshTokenRepository: Send + Sync {
    async fn create_refresh_token(
        &self,
        user_id: Uuid,
        session_id: Uuid,
        token_hash: &str,
        context: &AuthRequestContext,
        expires_at: OffsetDateTime,
    ) -> AppAuthResult<RefreshTokenRecord>;

    async fn find_by_token_hash(
        &self,
        token_hash: &str,
    ) -> AppAuthResult<Option<RefreshTokenRecord>>;

    async fn revoke_refresh_token(
        &self,
        token_id: Uuid,
        reason: &str,
        replaced_by_token_id: Option<Uuid>,
    ) -> AppAuthResult<()>;

    async fn revoke_all_for_user(&self, user_id: Uuid, reason: &str) -> AppAuthResult<()>;
}

// 审计日志（追加事件、按用户/全局查询）
#[async_trait]
pub trait AuthAuditRepository: Send + Sync {
    async fn append_event(
        &self,
        user_id: Option<Uuid>,
        event_type: &str,
        success: bool,
        context: &AuthRequestContext,
        failure_code: Option<&str>,
        failure_message: Option<&str>,
        metadata: Option<serde_json::Value>,
    ) -> AppAuthResult<()>;

    async fn list_for_user(
        &self,
        user_id: Uuid,
        limit: u64,
    ) -> AppAuthResult<Vec<AuthAuditLogItem>>;

    async fn list_all(&self, limit: u64) -> AppAuthResult<Vec<AuthAuditLogItem>>;
}

// Argon2 哈希（抽象实现，可替换）
#[async_trait]
pub trait PasswordHasher: Send + Sync {
    async fn hash_password(&self, password: &str) -> AppAuthResult<String>;
    async fn verify_password(&self, password: &str, hash: &str) -> AppAuthResult<bool>;
}

// JWT 签发和验签
#[async_trait]
pub trait TokenIssuer: Send + Sync {
    async fn issue_access_token(
        &self,
        user_id: Uuid,
        username: &str,
        role: &str,
        session_id: Uuid,
        jti: Uuid,
        status: &str,
        email_verified: bool,
    ) -> AppAuthResult<(String, i64)>;

    async fn verify_access_token(&self, token: &str) -> AppAuthResult<AccessTokenClaims>;
}

// 随机令牌生成 + hash（明文给用户，存 hash）
#[async_trait]
pub trait RefreshTokenGenerator: Send + Sync {
    async fn generate_refresh_token(&self) -> AppAuthResult<String>;
    async fn hash_refresh_token(&self, token: &str) -> AppAuthResult<String>;
}

// 邮件验证码生成 + hash
#[async_trait]
pub trait VerificationCodeGenerator: Send + Sync {
    async fn generate_code(&self, length: usize) -> AppAuthResult<String>;
    async fn hash_code(
        &self,
        purpose: EmailCodePurpose,
        code: &str,
        context: &str,
    ) -> AppAuthResult<String>;
}

// 发送模板邮件
#[async_trait]
pub trait Mailer: Send + Sync {
    async fn send_template_email(
        &self,
        to_email: &str,
        template_prefix: &str,
        context: serde_json::Value,
    ) -> AppAuthResult<()>;

    async fn health_check(&self) -> AppAuthResult<()>;
}

// 图形验证码创建和验证
#[async_trait]
pub trait CaptchaVerifier: Send + Sync {
    async fn create_captcha(&self) -> AppAuthResult<crate::CaptchaResponse>;
    async fn verify_captcha(&self, captcha_id: Uuid, answer: &str) -> AppAuthResult<()>;
}

// 限流检查
#[async_trait]
pub trait RateLimiter: Send + Sync {
    async fn check_and_increment(
        &self,
        key: &str,
        max_attempts: u64,
        ttl_seconds: u64,
    ) -> AppAuthResult<()>;

    async fn reset(&self, key: &str) -> AppAuthResult<()>;
}

// JWT 黑名单（jti 集合）
#[async_trait]
pub trait AccessTokenBlacklist: Send + Sync {
    async fn add_to_blacklist(&self, jti: Uuid, ttl_seconds: u64) -> AppAuthResult<()>;
    async fn is_blacklisted(&self, jti: Uuid) -> AppAuthResult<bool>;
}

#[async_trait]
pub trait LoginChallengeStore: Send + Sync {
    async fn put(&self, challenge: LoginChallenge, ttl_seconds: u64) -> AppAuthResult<()>;
    async fn get(&self, challenge_id: Uuid) -> AppAuthResult<Option<LoginChallenge>>;
    async fn consume(&self, challenge_id: Uuid) -> AppAuthResult<()>;
}

pub trait RoleGuard: Send + Sync {
    fn require_buyer(&self, user: &CurrentUser) -> AppAuthResult<()>;
    fn require_seller(&self, user: &CurrentUser) -> AppAuthResult<()>;
    fn require_admin(&self, user: &CurrentUser) -> AppAuthResult<()>;
}

#[derive(Debug, Clone)]
pub struct RegisterTxInput {
    pub new_user: NewUserRecord,
    pub password_hash: String,
    pub email_code_hash: String,
    pub context: AuthRequestContext,
}

#[derive(Debug, Clone)]
pub struct LoginVerifyTxInput {
    pub user_id: Uuid,
    pub email_normalized: String,
    pub challenge_id: Uuid,
    pub email_code_hash: String,
    pub session_id: Uuid,
    pub refresh_token_hash: String,
    pub refresh_expires_at: OffsetDateTime,
    pub last_login_at: OffsetDateTime,
    pub jti: Uuid,
    pub context: AuthRequestContext,
}

#[derive(Debug, Clone)]
pub struct RefreshRotateTxInput {
    pub user_id: Uuid,
    pub old_token_id: Uuid,
    pub session_id: Uuid,
    pub new_refresh_token_hash: String,
    pub refresh_expires_at: OffsetDateTime,
    pub jti: Uuid,
    pub context: AuthRequestContext,
}

#[derive(Debug, Clone)]
pub struct LogoutTxInput {
    pub user_id: Uuid,
    pub refresh_token_hash: String,
    pub access_token_jti: Uuid,
    pub context: AuthRequestContext,
}

#[derive(Debug, Clone)]
pub struct PasswordResetTxInput {
    pub user_id: Uuid,
    pub email_normalized: String,
    pub email_code_hash: String,
    pub new_password_hash: String,
    pub context: AuthRequestContext,
}

#[derive(Debug, Clone)]
pub struct ChangePasswordTxInput {
    pub user_id: Uuid,
    pub email_normalized: String,
    pub email_code_hash: String,
    pub new_password_hash: String,
    pub context: AuthRequestContext,
}

#[async_trait]
pub trait AuthWorkflowTxRepository: Send + Sync {
    async fn register_tx(&self, input: RegisterTxInput) -> AppAuthResult<UserAuthRecord>;
    async fn login_verify_tx(&self, input: LoginVerifyTxInput)
    -> AppAuthResult<RefreshTokenRecord>;
    async fn refresh_rotate_tx(
        &self,
        input: RefreshRotateTxInput,
    ) -> AppAuthResult<RefreshTokenRecord>;
    async fn logout_tx(&self, input: LogoutTxInput) -> AppAuthResult<()>;
    async fn reset_password_tx(&self, input: PasswordResetTxInput) -> AppAuthResult<()>;
    async fn change_password_tx(&self, input: ChangePasswordTxInput) -> AppAuthResult<()>;
}
