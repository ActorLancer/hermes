use async_trait::async_trait;
use rust_decimal::Decimal;
use sha2::{Digest, Sha256};
use sqlx::{PgPool, Row};
use time::OffsetDateTime;
use uuid::Uuid;

use app_assets::{
    AppAssetError, AppAssetResult, AssetEventPublisher, AssetFileSummary, AssetRepository,
    AssetSummary, AssetVersionSummary, BillingModel, ChangeRequirementItem, CompleteAssetFileInput,
    CreateListingRequest, CreateSalesPlanRequest, DeliveryMode, FileUploadedEventInput,
    IngestionJobSummary, LicenseScope, ListListingsFilter, ListingEventSummary, ListingStatus,
    ListingSummary, ListingVisibility, NewAssetFileInput, NewAssetInput, NewAssetVersionInput,
    PublicAssetSummary, QualityProfileSummary, RestoreListingRequest, ReviewHistoryItem,
    ReviewRecordSummary, ReviewStatusCurrent, ReviewStatusSummary, SalesPlanStatus,
    SalesPlanSummary, TableSummary, UpdateListingRequest, UpdateSalesPlanRequest,
};
use app_auth::{
    AppAuthError, AppAuthResult, AuthAuditLogItem, AuthAuditRepository, AuthRequestContext,
    AuthWorkflowTxRepository, ChangePasswordTxInput, CreateEmailCodeInput, CredentialRepository,
    EmailCodePurpose, EmailCodeRepository, LoginVerifyTxInput, LogoutTxInput, NewUserRecord,
    PasswordResetTxInput, RefreshRotateTxInput, RefreshTokenRecord, RefreshTokenRepository,
    RegisterTxInput, UserAuthRecord, UserRepository,
};
use domain_user::UserRole;

#[derive(Clone)]
pub struct SqlxAuthRepositories {
    pool: PgPool,
    nats_environment: String,
}

impl SqlxAuthRepositories {
    pub fn new(pool: PgPool) -> Self {
        let nats_environment =
            std::env::var("NATS_ENVIRONMENT").unwrap_or_else(|_| "dev".to_string());
        Self {
            pool,
            nats_environment,
        }
    }

    pub fn with_nats_environment(mut self, nats_environment: impl Into<String>) -> Self {
        self.nats_environment = nats_environment.into();
        self
    }

    fn role_from_str(value: &str) -> AppAuthResult<UserRole> {
        value.parse().map_err(|_| AppAuthError::Internal)
    }

    fn to_user(row: &sqlx::postgres::PgRow) -> AppAuthResult<UserAuthRecord> {
        Ok(UserAuthRecord {
            id: row.try_get("id").map_err(|_| AppAuthError::Internal)?,
            username: row
                .try_get("username")
                .map_err(|_| AppAuthError::Internal)?,
            email: row.try_get("email").map_err(|_| AppAuthError::Internal)?,
            email_normalized: row
                .try_get("email_normalized")
                .map_err(|_| AppAuthError::Internal)?,
            display_name: row
                .try_get("display_name")
                .map_err(|_| AppAuthError::Internal)?,
            role: Self::role_from_str(
                &row.try_get::<String, _>("role")
                    .map_err(|_| AppAuthError::Internal)?,
            )?,
            status: row.try_get("status").map_err(|_| AppAuthError::Internal)?,
            email_verified_at: row.try_get("email_verified_at").ok(),
        })
    }
}

#[async_trait]
impl UserRepository for SqlxAuthRepositories {
    async fn exists_username(&self, username: &str) -> AppAuthResult<bool> {
        let exists: bool =
            sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM users WHERE username = $1)")
                .bind(username)
                .fetch_one(&self.pool)
                .await
                .map_err(|_| AppAuthError::Internal)?;
        Ok(exists)
    }

    async fn exists_email_normalized(&self, email_normalized: &str) -> AppAuthResult<bool> {
        let exists: bool =
            sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM users WHERE email_normalized = $1)")
                .bind(email_normalized)
                .fetch_one(&self.pool)
                .await
                .map_err(|_| AppAuthError::Internal)?;
        Ok(exists)
    }

    async fn create_user(&self, new_user: NewUserRecord) -> AppAuthResult<UserAuthRecord> {
        let row = sqlx::query(
            r#"
            INSERT INTO users (
                username, email, email_normalized, display_name, role, status,
                email_verified_at, created_at, updated_at
            )
            VALUES ($1, $2, $3, $4, $5, 'active', $6, NOW(), NOW())
            RETURNING id, username, email, email_normalized, display_name, role, status, email_verified_at
            "#,
        )
        .bind(new_user.username)
        .bind(new_user.email)
        .bind(new_user.email_normalized)
        .bind(new_user.display_name)
        .bind(new_user.role.to_string())
        .bind(new_user.email_verified_at)
        .fetch_one(&self.pool)
        .await
        .map_err(|err| {
            let msg = err.to_string();
            if msg.contains("users_email_normalized_key") || msg.contains("users_email_key") {
                AppAuthError::EmailAlreadyRegistered
            } else if msg.contains("users_username_key") {
                AppAuthError::UsernameAlreadyRegistered
            } else {
                AppAuthError::Internal
            }
        })?;

        Self::to_user(&row)
    }

    async fn find_by_account(&self, account: &str) -> AppAuthResult<Option<UserAuthRecord>> {
        let row = sqlx::query(
            r#"
            SELECT id, username, email, email_normalized, display_name, role, status, email_verified_at
            FROM users
            WHERE username = $1 OR email_normalized = LOWER($1)
            LIMIT 1
            "#,
        )
        .bind(account)
        .fetch_optional(&self.pool)
        .await
        .map_err(|_| AppAuthError::Internal)?;

        row.map(|r| Self::to_user(&r)).transpose()
    }

    async fn find_by_id(&self, user_id: Uuid) -> AppAuthResult<Option<UserAuthRecord>> {
        let row = sqlx::query(
            r#"
            SELECT id, username, email, email_normalized, display_name, role, status, email_verified_at
            FROM users
            WHERE id = $1
            LIMIT 1
            "#,
        )
        .bind(user_id)
        .fetch_optional(&self.pool)
        .await
        .map_err(|_| AppAuthError::Internal)?;

        row.map(|r| Self::to_user(&r)).transpose()
    }

    async fn update_last_login_at(&self, user_id: Uuid, at: OffsetDateTime) -> AppAuthResult<()> {
        sqlx::query("UPDATE users SET last_login_at = $1, updated_at = NOW() WHERE id = $2")
            .bind(at)
            .bind(user_id)
            .execute(&self.pool)
            .await
            .map_err(|_| AppAuthError::Internal)?;
        Ok(())
    }
}

#[async_trait]
impl CredentialRepository for SqlxAuthRepositories {
    async fn get_password_hash(&self, user_id: Uuid) -> AppAuthResult<Option<String>> {
        sqlx::query_scalar("SELECT password_hash FROM user_credentials WHERE user_id = $1")
            .bind(user_id)
            .fetch_optional(&self.pool)
            .await
            .map_err(|_| AppAuthError::Internal)
    }

    async fn upsert_password_hash(&self, user_id: Uuid, password_hash: &str) -> AppAuthResult<()> {
        sqlx::query(
            r#"
            INSERT INTO user_credentials (
                user_id, password_hash, password_updated_at, created_at, updated_at
            )
            VALUES ($1, $2, NOW(), NOW(), NOW())
            ON CONFLICT (user_id)
            DO UPDATE
            SET password_hash = EXCLUDED.password_hash,
                password_updated_at = NOW(),
                updated_at = NOW()
            "#,
        )
        .bind(user_id)
        .bind(password_hash)
        .execute(&self.pool)
        .await
        .map_err(|_| AppAuthError::Internal)?;
        Ok(())
    }
}

#[async_trait]
impl EmailCodeRepository for SqlxAuthRepositories {
    async fn create_email_code(&self, input: CreateEmailCodeInput) -> AppAuthResult<()> {
        sqlx::query(
            r#"
            INSERT INTO email_verification_codes (
                id, purpose, user_id, email_normalized, email_masked, code_hash,
                challenge_id, attempts, max_attempts, expires_at, request_ip,
                user_agent, request_id, created_at
            ) VALUES (
                $1, $2, $3, $4, $5, $6,
                $7, 0, $8, $9, $10,
                $11, $12, NOW()
            )
            "#,
        )
        .bind(Uuid::now_v7())
        .bind(input.purpose.as_str())
        .bind(input.user_id)
        .bind(input.email_normalized)
        .bind(input.email_masked)
        .bind(input.code_hash)
        .bind(input.challenge_id)
        .bind(input.max_attempts as i32)
        .bind(input.expires_at)
        .bind(input.context.ip_address)
        .bind(input.context.user_agent)
        .bind(input.context.request_id)
        .execute(&self.pool)
        .await
        .map_err(|_| AppAuthError::Internal)?;

        Ok(())
    }

    async fn verify_and_consume_email_code(
        &self,
        purpose: EmailCodePurpose,
        email_normalized: &str,
        challenge_id: Option<Uuid>,
        code_hash: &str,
    ) -> AppAuthResult<()> {
        let row = sqlx::query(
            r#"
            SELECT id, attempts, max_attempts, expires_at, consumed_at
            FROM email_verification_codes
            WHERE purpose = $1
              AND email_normalized = $2
              AND code_hash = $3
              AND (($4::uuid IS NULL AND challenge_id IS NULL) OR challenge_id = $4)
            ORDER BY created_at DESC
            LIMIT 1
            "#,
        )
        .bind(purpose.as_str())
        .bind(email_normalized)
        .bind(code_hash)
        .bind(challenge_id)
        .fetch_optional(&self.pool)
        .await
        .map_err(|_| AppAuthError::Internal)?
        .ok_or(AppAuthError::InvalidEmailCode)?;

        let id: Uuid = row.try_get("id").map_err(|_| AppAuthError::Internal)?;
        let attempts: i32 = row
            .try_get("attempts")
            .map_err(|_| AppAuthError::Internal)?;
        let max_attempts: i32 = row
            .try_get("max_attempts")
            .map_err(|_| AppAuthError::Internal)?;
        let expires_at: OffsetDateTime = row
            .try_get("expires_at")
            .map_err(|_| AppAuthError::Internal)?;
        let consumed_at: Option<OffsetDateTime> = row
            .try_get("consumed_at")
            .map_err(|_| AppAuthError::Internal)?;

        if consumed_at.is_some() {
            return Err(AppAuthError::InvalidEmailCode);
        }
        if expires_at <= OffsetDateTime::now_utc() {
            return Err(AppAuthError::InvalidEmailCode);
        }
        if attempts >= max_attempts {
            return Err(AppAuthError::TooManyAttempts);
        }

        sqlx::query(
            "UPDATE email_verification_codes SET consumed_at = NOW(), attempts = attempts + 1 WHERE id = $1",
        )
        .bind(id)
        .execute(&self.pool)
        .await
        .map_err(|_| AppAuthError::Internal)?;

        Ok(())
    }
}

#[async_trait]
impl RefreshTokenRepository for SqlxAuthRepositories {
    async fn create_refresh_token(
        &self,
        user_id: Uuid,
        session_id: Uuid,
        token_hash: &str,
        context: &AuthRequestContext,
        expires_at: OffsetDateTime,
    ) -> AppAuthResult<RefreshTokenRecord> {
        let row = sqlx::query(
            r#"
            INSERT INTO refresh_tokens (
                id, user_id, session_id, token_hash, user_agent, ip_address,
                expires_at, created_at
            ) VALUES ($1, $2, $3, $4, $5, $6, $7, NOW())
            RETURNING id, user_id, session_id, token_hash, expires_at, revoked_at
            "#,
        )
        .bind(Uuid::now_v7())
        .bind(user_id)
        .bind(session_id)
        .bind(token_hash)
        .bind(&context.user_agent)
        .bind(&context.ip_address)
        .bind(expires_at)
        .fetch_one(&self.pool)
        .await
        .map_err(|_| AppAuthError::Internal)?;

        Ok(RefreshTokenRecord {
            id: row.try_get("id").map_err(|_| AppAuthError::Internal)?,
            user_id: row.try_get("user_id").map_err(|_| AppAuthError::Internal)?,
            session_id: row
                .try_get("session_id")
                .map_err(|_| AppAuthError::Internal)?,
            token_hash: row
                .try_get("token_hash")
                .map_err(|_| AppAuthError::Internal)?,
            expires_at: row
                .try_get("expires_at")
                .map_err(|_| AppAuthError::Internal)?,
            revoked_at: row
                .try_get("revoked_at")
                .map_err(|_| AppAuthError::Internal)?,
        })
    }

    async fn find_by_token_hash(
        &self,
        token_hash: &str,
    ) -> AppAuthResult<Option<RefreshTokenRecord>> {
        let row = sqlx::query(
            r#"
            SELECT id, user_id, session_id, token_hash, expires_at, revoked_at
            FROM refresh_tokens
            WHERE token_hash = $1
            LIMIT 1
            "#,
        )
        .bind(token_hash)
        .fetch_optional(&self.pool)
        .await
        .map_err(|_| AppAuthError::Internal)?;

        row.map(|r| {
            Ok(RefreshTokenRecord {
                id: r.try_get("id").map_err(|_| AppAuthError::Internal)?,
                user_id: r.try_get("user_id").map_err(|_| AppAuthError::Internal)?,
                session_id: r
                    .try_get("session_id")
                    .map_err(|_| AppAuthError::Internal)?,
                token_hash: r
                    .try_get("token_hash")
                    .map_err(|_| AppAuthError::Internal)?,
                expires_at: r
                    .try_get("expires_at")
                    .map_err(|_| AppAuthError::Internal)?,
                revoked_at: r
                    .try_get("revoked_at")
                    .map_err(|_| AppAuthError::Internal)?,
            })
        })
        .transpose()
    }

    async fn revoke_refresh_token(
        &self,
        token_id: Uuid,
        reason: &str,
        replaced_by_token_id: Option<Uuid>,
    ) -> AppAuthResult<()> {
        sqlx::query(
            "UPDATE refresh_tokens SET revoked_at = NOW(), revoked_reason = $2, replaced_by_token_id = $3 WHERE id = $1",
        )
        .bind(token_id)
        .bind(reason)
        .bind(replaced_by_token_id)
        .execute(&self.pool)
        .await
        .map_err(|_| AppAuthError::Internal)?;
        Ok(())
    }

    async fn revoke_all_for_user(&self, user_id: Uuid, reason: &str) -> AppAuthResult<()> {
        sqlx::query(
            "UPDATE refresh_tokens SET revoked_at = NOW(), revoked_reason = $2 WHERE user_id = $1 AND revoked_at IS NULL",
        )
        .bind(user_id)
        .bind(reason)
        .execute(&self.pool)
        .await
        .map_err(|_| AppAuthError::Internal)?;
        Ok(())
    }
}

#[async_trait]
impl AuthAuditRepository for SqlxAuthRepositories {
    async fn append_event(
        &self,
        user_id: Option<Uuid>,
        event_type: &str,
        success: bool,
        context: &AuthRequestContext,
        failure_code: Option<&str>,
        failure_message: Option<&str>,
        metadata: Option<serde_json::Value>,
    ) -> AppAuthResult<()> {
        let mut username: Option<String> = None;
        let mut email_hash: Option<String> = None;
        let mut role: Option<String> = None;
        if let Some(uid) = user_id
            && let Ok(Some(r)) = sqlx::query(
                "SELECT username, email_normalized, role FROM users WHERE id = $1 LIMIT 1",
            )
            .bind(uid)
            .fetch_optional(&self.pool)
            .await
        {
            username = r.try_get("username").ok();
            let email_normalized: Option<String> = r.try_get("email_normalized").ok();
            role = r.try_get("role").ok();
            if let Some(email) = email_normalized {
                let mut hasher = Sha256::new();
                hasher.update(email.as_bytes());
                email_hash = Some(hex::encode(hasher.finalize()));
            }
        }
        let session_id = metadata
            .as_ref()
            .and_then(|m| m.get("session_id"))
            .and_then(|v| v.as_str())
            .and_then(|v| Uuid::parse_str(v).ok());
        sqlx::query(
            r#"
            INSERT INTO auth_audit_logs (
                id, user_id, event_type, success,
                username, email_hash, role, session_id,
                failure_code, failure_message,
                ip_address, user_agent, request_id,
                metadata, created_at
            ) VALUES (
                $1, $2, $3, $4,
                $5, $6, $7, $8,
                $9, $10,
                $11, $12, $13,
                $14, NOW()
            )
            "#,
        )
        .bind(Uuid::now_v7())
        .bind(user_id)
        .bind(event_type)
        .bind(success)
        .bind(username)
        .bind(email_hash)
        .bind(role)
        .bind(session_id)
        .bind(failure_code)
        .bind(failure_message)
        .bind(&context.ip_address)
        .bind(&context.user_agent)
        .bind(&context.request_id)
        .bind(metadata)
        .execute(&self.pool)
        .await
        .map_err(|_| AppAuthError::Internal)?;
        Ok(())
    }

    async fn list_for_user(
        &self,
        user_id: Uuid,
        limit: u64,
    ) -> AppAuthResult<Vec<AuthAuditLogItem>> {
        let rows = sqlx::query(
            r#"
            SELECT id, event_type, success, failure_code, failure_message, request_id, created_at
            FROM auth_audit_logs
            WHERE user_id = $1
            ORDER BY created_at DESC
            LIMIT $2
            "#,
        )
        .bind(user_id)
        .bind(limit as i64)
        .fetch_all(&self.pool)
        .await
        .map_err(|_| AppAuthError::Internal)?;

        rows.into_iter()
            .map(|r| {
                Ok(AuthAuditLogItem {
                    id: r.try_get("id").map_err(|_| AppAuthError::Internal)?,
                    event_type: r
                        .try_get("event_type")
                        .map_err(|_| AppAuthError::Internal)?,
                    success: r.try_get("success").map_err(|_| AppAuthError::Internal)?,
                    failure_code: r
                        .try_get("failure_code")
                        .map_err(|_| AppAuthError::Internal)?,
                    failure_message: r
                        .try_get("failure_message")
                        .map_err(|_| AppAuthError::Internal)?,
                    request_id: r
                        .try_get("request_id")
                        .map_err(|_| AppAuthError::Internal)?,
                    created_at: r
                        .try_get::<OffsetDateTime, _>("created_at")
                        .map_err(|_| AppAuthError::Internal)?
                        .to_string(),
                })
            })
            .collect()
    }

    async fn list_all(&self, limit: u64) -> AppAuthResult<Vec<AuthAuditLogItem>> {
        let rows = sqlx::query(
            r#"
            SELECT id, event_type, success, failure_code, failure_message, request_id, created_at
            FROM auth_audit_logs
            ORDER BY created_at DESC
            LIMIT $1
            "#,
        )
        .bind(limit as i64)
        .fetch_all(&self.pool)
        .await
        .map_err(|_| AppAuthError::Internal)?;

        rows.into_iter()
            .map(|r| {
                Ok(AuthAuditLogItem {
                    id: r.try_get("id").map_err(|_| AppAuthError::Internal)?,
                    event_type: r
                        .try_get("event_type")
                        .map_err(|_| AppAuthError::Internal)?,
                    success: r.try_get("success").map_err(|_| AppAuthError::Internal)?,
                    failure_code: r
                        .try_get("failure_code")
                        .map_err(|_| AppAuthError::Internal)?,
                    failure_message: r
                        .try_get("failure_message")
                        .map_err(|_| AppAuthError::Internal)?,
                    request_id: r
                        .try_get("request_id")
                        .map_err(|_| AppAuthError::Internal)?,
                    created_at: r
                        .try_get::<OffsetDateTime, _>("created_at")
                        .map_err(|_| AppAuthError::Internal)?
                        .to_string(),
                })
            })
            .collect()
    }
}

#[async_trait]
impl AuthWorkflowTxRepository for SqlxAuthRepositories {
    async fn register_tx(&self, input: RegisterTxInput) -> AppAuthResult<UserAuthRecord> {
        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(|_| AppAuthError::Internal)?;

        let code_row = sqlx::query(
            r#"
            SELECT id, attempts, max_attempts, expires_at, consumed_at
            FROM email_verification_codes
            WHERE purpose = 'register'
              AND email_normalized = $1
              AND code_hash = $2
              AND challenge_id IS NULL
            ORDER BY created_at DESC
            LIMIT 1
            "#,
        )
        .bind(&input.new_user.email_normalized)
        .bind(&input.email_code_hash)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|_| AppAuthError::Internal)?
        .ok_or(AppAuthError::InvalidEmailCode)?;

        let code_id: Uuid = code_row.try_get("id").map_err(|_| AppAuthError::Internal)?;
        let attempts: i32 = code_row
            .try_get("attempts")
            .map_err(|_| AppAuthError::Internal)?;
        let max_attempts: i32 = code_row
            .try_get("max_attempts")
            .map_err(|_| AppAuthError::Internal)?;
        let expires_at: OffsetDateTime = code_row
            .try_get("expires_at")
            .map_err(|_| AppAuthError::Internal)?;
        let consumed_at: Option<OffsetDateTime> = code_row
            .try_get("consumed_at")
            .map_err(|_| AppAuthError::Internal)?;
        if consumed_at.is_some() || expires_at <= OffsetDateTime::now_utc() {
            return Err(AppAuthError::InvalidEmailCode);
        }
        if attempts >= max_attempts {
            return Err(AppAuthError::TooManyAttempts);
        }

        let row = sqlx::query(
            r#"
            INSERT INTO users (
                username, email, email_normalized, display_name, role, status,
                email_verified_at, created_at, updated_at
            )
            VALUES ($1, $2, $3, $4, $5, 'active', $6, NOW(), NOW())
            RETURNING id, username, email, email_normalized, display_name, role, status, email_verified_at
            "#,
        )
        .bind(input.new_user.username)
        .bind(input.new_user.email)
        .bind(input.new_user.email_normalized)
        .bind(input.new_user.display_name)
        .bind(input.new_user.role.to_string())
        .bind(input.new_user.email_verified_at)
        .fetch_one(&mut *tx)
        .await
        .map_err(|err| {
            let msg = err.to_string();
            if msg.contains("users_email_normalized_key") || msg.contains("users_email_key") {
                AppAuthError::EmailAlreadyRegistered
            } else if msg.contains("users_username_key") {
                AppAuthError::UsernameAlreadyRegistered
            } else {
                AppAuthError::Internal
            }
        })?;
        let user = Self::to_user(&row)?;

        sqlx::query(
            r#"
            INSERT INTO user_role_assignments (
                id, user_id, role_code, assigned_reason, created_at, updated_at
            )
            VALUES ($1, $2, $3, 'register default role', NOW(), NOW())
            ON CONFLICT DO NOTHING
            "#,
        )
        .bind(Uuid::now_v7())
        .bind(user.id)
        .bind(user.role.to_string())
        .execute(&mut *tx)
        .await
        .map_err(|_| AppAuthError::Internal)?;

        sqlx::query(
            r#"
            INSERT INTO user_credentials (
                user_id, password_hash, password_updated_at, created_at, updated_at
            )
            VALUES ($1, $2, NOW(), NOW(), NOW())
            "#,
        )
        .bind(user.id)
        .bind(&input.password_hash)
        .execute(&mut *tx)
        .await
        .map_err(|_| AppAuthError::Internal)?;

        sqlx::query(
            "UPDATE email_verification_codes SET consumed_at = NOW(), attempts = attempts + 1 WHERE id = $1",
        )
        .bind(code_id)
        .execute(&mut *tx)
        .await
        .map_err(|_| AppAuthError::Internal)?;

        sqlx::query(
            r#"
            INSERT INTO auth_audit_logs (
                id, user_id, event_type, success,
                failure_code, failure_message,
                ip_address, user_agent, request_id,
                metadata, created_at
            ) VALUES (
                $1, $2, 'register_succeeded', true,
                NULL, NULL,
                $3, $4, $5,
                NULL, NOW()
            )
            "#,
        )
        .bind(Uuid::now_v7())
        .bind(user.id)
        .bind(&input.context.ip_address)
        .bind(&input.context.user_agent)
        .bind(&input.context.request_id)
        .execute(&mut *tx)
        .await
        .map_err(|_| AppAuthError::Internal)?;

        tx.commit().await.map_err(|_| AppAuthError::Internal)?;
        Ok(user)
    }

    async fn login_verify_tx(
        &self,
        input: LoginVerifyTxInput,
    ) -> AppAuthResult<RefreshTokenRecord> {
        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(|_| AppAuthError::Internal)?;

        let code_row = sqlx::query(
            r#"
            SELECT id, attempts, max_attempts, expires_at, consumed_at
            FROM email_verification_codes
            WHERE purpose = 'login'
              AND email_normalized = $1
              AND code_hash = $2
              AND challenge_id = $3
            ORDER BY created_at DESC
            LIMIT 1
            "#,
        )
        .bind(&input.email_normalized)
        .bind(&input.email_code_hash)
        .bind(input.challenge_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|_| AppAuthError::Internal)?
        .ok_or(AppAuthError::InvalidEmailCode)?;

        let code_id: Uuid = code_row.try_get("id").map_err(|_| AppAuthError::Internal)?;
        let attempts: i32 = code_row
            .try_get("attempts")
            .map_err(|_| AppAuthError::Internal)?;
        let max_attempts: i32 = code_row
            .try_get("max_attempts")
            .map_err(|_| AppAuthError::Internal)?;
        let expires_at: OffsetDateTime = code_row
            .try_get("expires_at")
            .map_err(|_| AppAuthError::Internal)?;
        let consumed_at: Option<OffsetDateTime> = code_row
            .try_get("consumed_at")
            .map_err(|_| AppAuthError::Internal)?;
        if consumed_at.is_some() || expires_at <= OffsetDateTime::now_utc() {
            return Err(AppAuthError::InvalidEmailCode);
        }
        if attempts >= max_attempts {
            return Err(AppAuthError::TooManyAttempts);
        }

        sqlx::query(
            "UPDATE email_verification_codes SET consumed_at = NOW(), attempts = attempts + 1 WHERE id = $1",
        )
        .bind(code_id)
        .execute(&mut *tx)
        .await
        .map_err(|_| AppAuthError::Internal)?;

        let refresh = sqlx::query(
            r#"
            INSERT INTO refresh_tokens (
                id, user_id, session_id, token_hash, user_agent, ip_address,
                expires_at, created_at
            ) VALUES ($1, $2, $3, $4, $5, $6, $7, NOW())
            RETURNING id, user_id, session_id, token_hash, expires_at, revoked_at
            "#,
        )
        .bind(Uuid::now_v7())
        .bind(input.user_id)
        .bind(input.session_id)
        .bind(&input.refresh_token_hash)
        .bind(&input.context.user_agent)
        .bind(&input.context.ip_address)
        .bind(input.refresh_expires_at)
        .fetch_one(&mut *tx)
        .await
        .map_err(|_| AppAuthError::Internal)?;
        let refresh_record = RefreshTokenRecord {
            id: refresh.try_get("id").map_err(|_| AppAuthError::Internal)?,
            user_id: refresh
                .try_get("user_id")
                .map_err(|_| AppAuthError::Internal)?,
            session_id: refresh
                .try_get("session_id")
                .map_err(|_| AppAuthError::Internal)?,
            token_hash: refresh
                .try_get("token_hash")
                .map_err(|_| AppAuthError::Internal)?,
            expires_at: refresh
                .try_get("expires_at")
                .map_err(|_| AppAuthError::Internal)?,
            revoked_at: refresh
                .try_get("revoked_at")
                .map_err(|_| AppAuthError::Internal)?,
        };

        sqlx::query("UPDATE users SET last_login_at = $1, updated_at = NOW() WHERE id = $2")
            .bind(input.last_login_at)
            .bind(input.user_id)
            .execute(&mut *tx)
            .await
            .map_err(|_| AppAuthError::Internal)?;

        sqlx::query(
            r#"
            INSERT INTO auth_audit_logs (
                id, user_id, event_type, success, failure_code, failure_message,
                ip_address, user_agent, request_id, metadata, created_at
            ) VALUES (
                $1, $2, 'login_succeeded', true, NULL, NULL,
                $3, $4, $5, $6, NOW()
            )
            "#,
        )
        .bind(Uuid::now_v7())
        .bind(input.user_id)
        .bind(&input.context.ip_address)
        .bind(&input.context.user_agent)
        .bind(&input.context.request_id)
        .bind(serde_json::json!({"session_id": input.session_id, "jti": input.jti}))
        .execute(&mut *tx)
        .await
        .map_err(|_| AppAuthError::Internal)?;

        tx.commit().await.map_err(|_| AppAuthError::Internal)?;
        Ok(refresh_record)
    }

    async fn refresh_rotate_tx(
        &self,
        input: RefreshRotateTxInput,
    ) -> AppAuthResult<RefreshTokenRecord> {
        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(|_| AppAuthError::Internal)?;

        let row = sqlx::query(
            r#"
            INSERT INTO refresh_tokens (
                id, user_id, session_id, token_hash, user_agent, ip_address,
                expires_at, created_at
            ) VALUES ($1, $2, $3, $4, $5, $6, $7, NOW())
            RETURNING id, user_id, session_id, token_hash, expires_at, revoked_at
            "#,
        )
        .bind(Uuid::now_v7())
        .bind(input.user_id)
        .bind(input.session_id)
        .bind(&input.new_refresh_token_hash)
        .bind(&input.context.user_agent)
        .bind(&input.context.ip_address)
        .bind(input.refresh_expires_at)
        .fetch_one(&mut *tx)
        .await
        .map_err(|_| AppAuthError::Internal)?;

        sqlx::query(
            "UPDATE refresh_tokens SET revoked_at = NOW(), revoked_reason = 'rotated', replaced_by_token_id = $2 WHERE id = $1",
        )
        .bind(input.old_token_id)
        .bind(row.try_get::<Uuid, _>("id").map_err(|_| AppAuthError::Internal)?)
        .execute(&mut *tx)
        .await
        .map_err(|_| AppAuthError::Internal)?;

        sqlx::query(
            r#"
            INSERT INTO auth_audit_logs (
                id, user_id, event_type, success, failure_code, failure_message,
                ip_address, user_agent, request_id, metadata, created_at
            ) VALUES (
                $1, $2, 'refresh_succeeded', true, NULL, NULL,
                $3, $4, $5, $6, NOW()
            )
            "#,
        )
        .bind(Uuid::now_v7())
        .bind(input.user_id)
        .bind(&input.context.ip_address)
        .bind(&input.context.user_agent)
        .bind(&input.context.request_id)
        .bind(serde_json::json!({"jti": input.jti}))
        .execute(&mut *tx)
        .await
        .map_err(|_| AppAuthError::Internal)?;

        tx.commit().await.map_err(|_| AppAuthError::Internal)?;

        Ok(RefreshTokenRecord {
            id: row.try_get("id").map_err(|_| AppAuthError::Internal)?,
            user_id: row.try_get("user_id").map_err(|_| AppAuthError::Internal)?,
            session_id: row
                .try_get("session_id")
                .map_err(|_| AppAuthError::Internal)?,
            token_hash: row
                .try_get("token_hash")
                .map_err(|_| AppAuthError::Internal)?,
            expires_at: row
                .try_get("expires_at")
                .map_err(|_| AppAuthError::Internal)?,
            revoked_at: row
                .try_get("revoked_at")
                .map_err(|_| AppAuthError::Internal)?,
        })
    }

    async fn logout_tx(&self, input: LogoutTxInput) -> AppAuthResult<()> {
        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(|_| AppAuthError::Internal)?;

        if let Some(row) =
            sqlx::query("SELECT id FROM refresh_tokens WHERE token_hash = $1 LIMIT 1")
                .bind(&input.refresh_token_hash)
                .fetch_optional(&mut *tx)
                .await
                .map_err(|_| AppAuthError::Internal)?
        {
            let token_id: Uuid = row.try_get("id").map_err(|_| AppAuthError::Internal)?;
            sqlx::query(
                "UPDATE refresh_tokens SET revoked_at = NOW(), revoked_reason = 'logout' WHERE id = $1",
            )
            .bind(token_id)
            .execute(&mut *tx)
            .await
            .map_err(|_| AppAuthError::Internal)?;
        }

        sqlx::query(
            r#"
            INSERT INTO auth_audit_logs (
                id, user_id, event_type, success, failure_code, failure_message,
                ip_address, user_agent, request_id, metadata, created_at
            ) VALUES (
                $1, $2, 'logout_succeeded', true, NULL, NULL,
                $3, $4, $5, $6, NOW()
            )
            "#,
        )
        .bind(Uuid::now_v7())
        .bind(input.user_id)
        .bind(&input.context.ip_address)
        .bind(&input.context.user_agent)
        .bind(&input.context.request_id)
        .bind(serde_json::json!({"jti": input.access_token_jti}))
        .execute(&mut *tx)
        .await
        .map_err(|_| AppAuthError::Internal)?;

        tx.commit().await.map_err(|_| AppAuthError::Internal)
    }

    async fn reset_password_tx(&self, input: PasswordResetTxInput) -> AppAuthResult<()> {
        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(|_| AppAuthError::Internal)?;

        let code_row = sqlx::query(
            r#"
            SELECT id, attempts, max_attempts, expires_at, consumed_at
            FROM email_verification_codes
            WHERE purpose = 'forgot_password'
              AND email_normalized = $1
              AND code_hash = $2
              AND challenge_id IS NULL
            ORDER BY created_at DESC
            LIMIT 1
            "#,
        )
        .bind(&input.email_normalized)
        .bind(&input.email_code_hash)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|_| AppAuthError::Internal)?
        .ok_or(AppAuthError::InvalidEmailCode)?;
        let code_id: Uuid = code_row.try_get("id").map_err(|_| AppAuthError::Internal)?;
        let attempts: i32 = code_row
            .try_get("attempts")
            .map_err(|_| AppAuthError::Internal)?;
        let max_attempts: i32 = code_row
            .try_get("max_attempts")
            .map_err(|_| AppAuthError::Internal)?;
        let expires_at: OffsetDateTime = code_row
            .try_get("expires_at")
            .map_err(|_| AppAuthError::Internal)?;
        let consumed_at: Option<OffsetDateTime> = code_row
            .try_get("consumed_at")
            .map_err(|_| AppAuthError::Internal)?;
        if consumed_at.is_some() || expires_at <= OffsetDateTime::now_utc() {
            return Err(AppAuthError::InvalidEmailCode);
        }
        if attempts >= max_attempts {
            return Err(AppAuthError::TooManyAttempts);
        }

        sqlx::query(
            "UPDATE email_verification_codes SET consumed_at = NOW(), attempts = attempts + 1 WHERE id = $1",
        )
        .bind(code_id)
        .execute(&mut *tx)
        .await
        .map_err(|_| AppAuthError::Internal)?;

        sqlx::query(
            r#"
            INSERT INTO user_credentials (
                user_id, password_hash, password_updated_at, created_at, updated_at
            )
            VALUES ($1, $2, NOW(), NOW(), NOW())
            ON CONFLICT (user_id)
            DO UPDATE SET
                password_hash = EXCLUDED.password_hash,
                password_updated_at = NOW(),
                updated_at = NOW()
            "#,
        )
        .bind(input.user_id)
        .bind(&input.new_password_hash)
        .execute(&mut *tx)
        .await
        .map_err(|_| AppAuthError::Internal)?;

        sqlx::query(
            "UPDATE refresh_tokens SET revoked_at = NOW(), revoked_reason = 'password_reset' WHERE user_id = $1 AND revoked_at IS NULL",
        )
        .bind(input.user_id)
        .execute(&mut *tx)
        .await
        .map_err(|_| AppAuthError::Internal)?;

        sqlx::query(
            r#"
            INSERT INTO auth_audit_logs (
                id, user_id, event_type, success, failure_code, failure_message,
                ip_address, user_agent, request_id, metadata, created_at
            ) VALUES (
                $1, $2, 'reset_password_succeeded', true, NULL, NULL,
                $3, $4, $5, NULL, NOW()
            )
            "#,
        )
        .bind(Uuid::now_v7())
        .bind(input.user_id)
        .bind(&input.context.ip_address)
        .bind(&input.context.user_agent)
        .bind(&input.context.request_id)
        .execute(&mut *tx)
        .await
        .map_err(|_| AppAuthError::Internal)?;

        tx.commit().await.map_err(|_| AppAuthError::Internal)
    }

    async fn change_password_tx(&self, input: ChangePasswordTxInput) -> AppAuthResult<()> {
        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(|_| AppAuthError::Internal)?;

        let code_row = sqlx::query(
            r#"
            SELECT id, attempts, max_attempts, expires_at, consumed_at
            FROM email_verification_codes
            WHERE purpose = 'change_password'
              AND email_normalized = $1
              AND code_hash = $2
              AND challenge_id IS NULL
            ORDER BY created_at DESC
            LIMIT 1
            "#,
        )
        .bind(&input.email_normalized)
        .bind(&input.email_code_hash)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|_| AppAuthError::Internal)?
        .ok_or(AppAuthError::InvalidEmailCode)?;
        let code_id: Uuid = code_row.try_get("id").map_err(|_| AppAuthError::Internal)?;
        let attempts: i32 = code_row
            .try_get("attempts")
            .map_err(|_| AppAuthError::Internal)?;
        let max_attempts: i32 = code_row
            .try_get("max_attempts")
            .map_err(|_| AppAuthError::Internal)?;
        let expires_at: OffsetDateTime = code_row
            .try_get("expires_at")
            .map_err(|_| AppAuthError::Internal)?;
        let consumed_at: Option<OffsetDateTime> = code_row
            .try_get("consumed_at")
            .map_err(|_| AppAuthError::Internal)?;
        if consumed_at.is_some() || expires_at <= OffsetDateTime::now_utc() {
            return Err(AppAuthError::InvalidEmailCode);
        }
        if attempts >= max_attempts {
            return Err(AppAuthError::TooManyAttempts);
        }

        sqlx::query(
            "UPDATE email_verification_codes SET consumed_at = NOW(), attempts = attempts + 1 WHERE id = $1",
        )
        .bind(code_id)
        .execute(&mut *tx)
        .await
        .map_err(|_| AppAuthError::Internal)?;

        sqlx::query(
            r#"
            INSERT INTO user_credentials (
                user_id, password_hash, password_updated_at, created_at, updated_at
            )
            VALUES ($1, $2, NOW(), NOW(), NOW())
            ON CONFLICT (user_id)
            DO UPDATE SET
                password_hash = EXCLUDED.password_hash,
                password_updated_at = NOW(),
                updated_at = NOW()
            "#,
        )
        .bind(input.user_id)
        .bind(&input.new_password_hash)
        .execute(&mut *tx)
        .await
        .map_err(|_| AppAuthError::Internal)?;

        sqlx::query(
            "UPDATE refresh_tokens SET revoked_at = NOW(), revoked_reason = 'password_change' WHERE user_id = $1 AND revoked_at IS NULL",
        )
        .bind(input.user_id)
        .execute(&mut *tx)
        .await
        .map_err(|_| AppAuthError::Internal)?;

        sqlx::query(
            r#"
            INSERT INTO auth_audit_logs (
                id, user_id, event_type, success, failure_code, failure_message,
                ip_address, user_agent, request_id, metadata, created_at
            ) VALUES (
                $1, $2, 'change_password_succeeded', true, NULL, NULL,
                $3, $4, $5, NULL, NOW()
            )
            "#,
        )
        .bind(Uuid::now_v7())
        .bind(input.user_id)
        .bind(&input.context.ip_address)
        .bind(&input.context.user_agent)
        .bind(&input.context.request_id)
        .execute(&mut *tx)
        .await
        .map_err(|_| AppAuthError::Internal)?;

        tx.commit().await.map_err(|_| AppAuthError::Internal)
    }
}

fn map_asset_error(err: sqlx::Error) -> AppAssetError {
    map_asset_error_message(&err.to_string())
}

fn map_asset_error_message(msg: &str) -> AppAssetError {
    if msg.contains("uq_data_asset_files_asset_version")
        || msg.contains("data_asset_files_asset_id_version_id_key")
    {
        AppAssetError::Conflict("upload already exists for this asset version".to_string())
    } else if msg.contains("data_assets_slug_key") {
        AppAssetError::Conflict("slug already exists".to_string())
    } else if msg.contains("uq_listings_slug") || msg.contains("listings_slug_key") {
        AppAssetError::Conflict("listing slug already exists".to_string())
    } else if msg.contains("uq_listings_one_active_per_asset_version") {
        AppAssetError::Conflict("active listing already exists for this asset version".to_string())
    } else if msg.contains("uq_listings_idempotency") {
        AppAssetError::Conflict("duplicate listing idempotency key".to_string())
    } else if msg.contains("uq_sales_plans_idempotency") {
        AppAssetError::Conflict("duplicate sales plan idempotency key".to_string())
    } else if msg.contains("uq_sales_plan_versions_plan_no") {
        AppAssetError::Conflict("duplicate sales plan version".to_string())
    } else if msg.contains("duplicate key value") {
        AppAssetError::Conflict("duplicate key".to_string())
    } else {
        AppAssetError::Internal
    }
}

fn normalize_optional_non_empty(value: Option<String>) -> Option<String> {
    value
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

fn derive_change_decision_reason(reason: Option<String>, comment: Option<String>) -> String {
    reason
        .or(comment)
        .unwrap_or_else(|| "See change requirements".to_string())
}

fn build_change_requirements_payload(
    reason: Option<String>,
    change_requirements: &[ChangeRequirementItem],
) -> serde_json::Value {
    serde_json::json!({
        "reason": reason,
        "requirements": change_requirements,
    })
}

fn optional_uuid_from_string(value: &Option<String>) -> Option<Uuid> {
    value.as_deref().and_then(|raw| Uuid::parse_str(raw).ok())
}

fn row_to_asset_summary(row: &sqlx::postgres::PgRow) -> AppAssetResult<AssetSummary> {
    let tags: sqlx::types::Json<Vec<String>> =
        row.try_get("tags").map_err(|_| AppAssetError::Internal)?;
    Ok(AssetSummary {
        id: row.try_get("id").map_err(|_| AppAssetError::Internal)?,
        owner_user_id: row
            .try_get("owner_user_id")
            .map_err(|_| AppAssetError::Internal)?,
        title: row.try_get("title").map_err(|_| AppAssetError::Internal)?,
        slug: row.try_get("slug").map_err(|_| AppAssetError::Internal)?,
        description: row
            .try_get("description")
            .map_err(|_| AppAssetError::Internal)?,
        category: row
            .try_get("category")
            .map_err(|_| AppAssetError::Internal)?,
        tags: tags.0,
        visibility: row
            .try_get("visibility")
            .map_err(|_| AppAssetError::Internal)?,
        status: row.try_get("status").map_err(|_| AppAssetError::Internal)?,
        current_version_id: row
            .try_get("current_version_id")
            .map_err(|_| AppAssetError::Internal)?,
        created_at: row
            .try_get("created_at")
            .map_err(|_| AppAssetError::Internal)?,
        updated_at: row
            .try_get("updated_at")
            .map_err(|_| AppAssetError::Internal)?,
    })
}

fn row_to_version_summary(row: &sqlx::postgres::PgRow) -> AppAssetResult<AssetVersionSummary> {
    Ok(AssetVersionSummary {
        id: row.try_get("id").map_err(|_| AppAssetError::Internal)?,
        asset_id: row
            .try_get("asset_id")
            .map_err(|_| AppAssetError::Internal)?,
        version_no: row
            .try_get("version_no")
            .map_err(|_| AppAssetError::Internal)?,
        version_label: row
            .try_get("version_label")
            .map_err(|_| AppAssetError::Internal)?,
        status: row.try_get("status").map_err(|_| AppAssetError::Internal)?,
        schema_fingerprint: row
            .try_get("schema_fingerprint")
            .map_err(|_| AppAssetError::Internal)?,
        content_fingerprint: row
            .try_get("content_fingerprint")
            .map_err(|_| AppAssetError::Internal)?,
        raw_total_bytes: row
            .try_get("raw_total_bytes")
            .map_err(|_| AppAssetError::Internal)?,
        parquet_total_bytes: row
            .try_get("parquet_total_bytes")
            .map_err(|_| AppAssetError::Internal)?,
        row_count: row
            .try_get("row_count")
            .map_err(|_| AppAssetError::Internal)?,
        table_count: row
            .try_get("table_count")
            .map_err(|_| AppAssetError::Internal)?,
        created_by: row
            .try_get("created_by")
            .map_err(|_| AppAssetError::Internal)?,
        created_at: row
            .try_get("created_at")
            .map_err(|_| AppAssetError::Internal)?,
        updated_at: row
            .try_get("updated_at")
            .map_err(|_| AppAssetError::Internal)?,
    })
}

fn row_to_file_summary(row: &sqlx::postgres::PgRow) -> AppAssetResult<AssetFileSummary> {
    Ok(AssetFileSummary {
        id: row.try_get("id").map_err(|_| AppAssetError::Internal)?,
        asset_id: row
            .try_get("asset_id")
            .map_err(|_| AppAssetError::Internal)?,
        version_id: row
            .try_get("version_id")
            .map_err(|_| AppAssetError::Internal)?,
        owner_user_id: row
            .try_get("owner_user_id")
            .map_err(|_| AppAssetError::Internal)?,
        original_filename: row
            .try_get("original_filename")
            .map_err(|_| AppAssetError::Internal)?,
        safe_filename: row
            .try_get("safe_filename")
            .map_err(|_| AppAssetError::Internal)?,
        file_ext: row
            .try_get("file_ext")
            .map_err(|_| AppAssetError::Internal)?,
        declared_mime: row
            .try_get("declared_mime")
            .map_err(|_| AppAssetError::Internal)?,
        detected_mime: row
            .try_get("detected_mime")
            .map_err(|_| AppAssetError::Internal)?,
        detected_format: row
            .try_get("detected_format")
            .map_err(|_| AppAssetError::Internal)?,
        file_role: row
            .try_get("file_role")
            .map_err(|_| AppAssetError::Internal)?,
        size_bytes: row
            .try_get("size_bytes")
            .map_err(|_| AppAssetError::Internal)?,
        sha256: row.try_get("sha256").map_err(|_| AppAssetError::Internal)?,
        blake3: row.try_get("blake3").map_err(|_| AppAssetError::Internal)?,
        minio_bucket: row
            .try_get("minio_bucket")
            .map_err(|_| AppAssetError::Internal)?,
        minio_object_key: row
            .try_get("minio_object_key")
            .map_err(|_| AppAssetError::Internal)?,
        minio_etag: row
            .try_get("minio_etag")
            .map_err(|_| AppAssetError::Internal)?,
        upload_status: row
            .try_get("upload_status")
            .map_err(|_| AppAssetError::Internal)?,
        ingestion_status: row
            .try_get("ingestion_status")
            .map_err(|_| AppAssetError::Internal)?,
        created_at: row
            .try_get("created_at")
            .map_err(|_| AppAssetError::Internal)?,
        uploaded_at: row
            .try_get("uploaded_at")
            .map_err(|_| AppAssetError::Internal)?,
        completed_at: row
            .try_get("completed_at")
            .map_err(|_| AppAssetError::Internal)?,
    })
}

fn row_to_table_summary(row: &sqlx::postgres::PgRow) -> AppAssetResult<TableSummary> {
    Ok(TableSummary {
        id: row.try_get("id").map_err(|_| AppAssetError::Internal)?,
        table_name: row
            .try_get("table_name")
            .map_err(|_| AppAssetError::Internal)?,
        display_name: row
            .try_get("display_name")
            .map_err(|_| AppAssetError::Internal)?,
        row_count: row
            .try_get("row_count")
            .map_err(|_| AppAssetError::Internal)?,
        column_count: row
            .try_get("column_count")
            .map_err(|_| AppAssetError::Internal)?,
        schema_json: row
            .try_get("schema_json")
            .map_err(|_| AppAssetError::Internal)?,
    })
}

fn row_to_profile_summary(row: &sqlx::postgres::PgRow) -> AppAssetResult<QualityProfileSummary> {
    Ok(QualityProfileSummary {
        id: row.try_get("id").map_err(|_| AppAssetError::Internal)?,
        table_id: row
            .try_get("table_id")
            .map_err(|_| AppAssetError::Internal)?,
        row_count: row
            .try_get("row_count")
            .map_err(|_| AppAssetError::Internal)?,
        column_count: row
            .try_get("column_count")
            .map_err(|_| AppAssetError::Internal)?,
        file_count: row
            .try_get("file_count")
            .map_err(|_| AppAssetError::Internal)?,
        parquet_size_bytes: row
            .try_get("parquet_size_bytes")
            .map_err(|_| AppAssetError::Internal)?,
        raw_size_bytes: row
            .try_get("raw_size_bytes")
            .map_err(|_| AppAssetError::Internal)?,
        completeness_score: row
            .try_get("completeness_score")
            .map_err(|_| AppAssetError::Internal)?,
        uniqueness_score: row
            .try_get("uniqueness_score")
            .map_err(|_| AppAssetError::Internal)?,
        validity_score: row
            .try_get("validity_score")
            .map_err(|_| AppAssetError::Internal)?,
        consistency_score: row
            .try_get("consistency_score")
            .map_err(|_| AppAssetError::Internal)?,
        overall_score: row
            .try_get("overall_score")
            .map_err(|_| AppAssetError::Internal)?,
        profile_json: row
            .try_get("profile_json")
            .map_err(|_| AppAssetError::Internal)?,
        generated_at: row
            .try_get("generated_at")
            .map_err(|_| AppAssetError::Internal)?,
    })
}

fn row_to_job_summary(row: &sqlx::postgres::PgRow) -> AppAssetResult<IngestionJobSummary> {
    Ok(IngestionJobSummary {
        id: row.try_get("id").map_err(|_| AppAssetError::Internal)?,
        asset_id: row
            .try_get("asset_id")
            .map_err(|_| AppAssetError::Internal)?,
        version_id: row
            .try_get("version_id")
            .map_err(|_| AppAssetError::Internal)?,
        source_file_id: row
            .try_get("source_file_id")
            .map_err(|_| AppAssetError::Internal)?,
        job_type: row
            .try_get("job_type")
            .map_err(|_| AppAssetError::Internal)?,
        status: row.try_get("status").map_err(|_| AppAssetError::Internal)?,
        attempt_count: row
            .try_get("attempt_count")
            .map_err(|_| AppAssetError::Internal)?,
        idempotency_key: row
            .try_get("idempotency_key")
            .map_err(|_| AppAssetError::Internal)?,
        input_format: row
            .try_get("input_format")
            .map_err(|_| AppAssetError::Internal)?,
        output_summary: row
            .try_get("output_summary")
            .map_err(|_| AppAssetError::Internal)?,
        error_code: row
            .try_get("error_code")
            .map_err(|_| AppAssetError::Internal)?,
        error_message: row
            .try_get("error_message")
            .map_err(|_| AppAssetError::Internal)?,
        started_at: row
            .try_get("started_at")
            .map_err(|_| AppAssetError::Internal)?,
        finished_at: row
            .try_get("finished_at")
            .map_err(|_| AppAssetError::Internal)?,
        created_at: row
            .try_get("created_at")
            .map_err(|_| AppAssetError::Internal)?,
        updated_at: row
            .try_get("updated_at")
            .map_err(|_| AppAssetError::Internal)?,
    })
}

fn row_to_review_summary(row: &sqlx::postgres::PgRow) -> AppAssetResult<ReviewRecordSummary> {
    Ok(ReviewRecordSummary {
        id: row.try_get("id").map_err(|_| AppAssetError::Internal)?,
        asset_id: row
            .try_get("asset_id")
            .map_err(|_| AppAssetError::Internal)?,
        version_id: row
            .try_get("version_id")
            .map_err(|_| AppAssetError::Internal)?,
        reviewer_user_id: row
            .try_get("reviewer_user_id")
            .map_err(|_| AppAssetError::Internal)?,
        review_status: row
            .try_get("review_status")
            .map_err(|_| AppAssetError::Internal)?,
        review_comment: row
            .try_get("review_comment")
            .map_err(|_| AppAssetError::Internal)?,
        rejection_reason: row
            .try_get("rejection_reason")
            .map_err(|_| AppAssetError::Internal)?,
        submitted_at: row
            .try_get("submitted_at")
            .map_err(|_| AppAssetError::Internal)?,
        reviewed_at: row
            .try_get("reviewed_at")
            .map_err(|_| AppAssetError::Internal)?,
        created_at: row
            .try_get("created_at")
            .map_err(|_| AppAssetError::Internal)?,
    })
}

fn row_to_review_history_item(row: &sqlx::postgres::PgRow) -> AppAssetResult<ReviewHistoryItem> {
    Ok(ReviewHistoryItem {
        review_request_id: row
            .try_get("review_request_id")
            .map_err(|_| AppAssetError::Internal)?,
        review_round: row
            .try_get("review_round")
            .map_err(|_| AppAssetError::Internal)?,
        status: row.try_get("status").map_err(|_| AppAssetError::Internal)?,
        submitted_at: row
            .try_get("submitted_at")
            .map_err(|_| AppAssetError::Internal)?,
        decided_at: row
            .try_get("decided_at")
            .map_err(|_| AppAssetError::Internal)?,
        decision_reason: row
            .try_get("decision_reason")
            .map_err(|_| AppAssetError::Internal)?,
    })
}

fn row_to_public_asset_summary(row: &sqlx::postgres::PgRow) -> AppAssetResult<PublicAssetSummary> {
    let tags: sqlx::types::Json<Vec<String>> =
        row.try_get("tags").map_err(|_| AppAssetError::Internal)?;
    Ok(PublicAssetSummary {
        id: row.try_get("id").map_err(|_| AppAssetError::Internal)?,
        slug: row.try_get("slug").map_err(|_| AppAssetError::Internal)?,
        title: row.try_get("title").map_err(|_| AppAssetError::Internal)?,
        description: row
            .try_get("description")
            .map_err(|_| AppAssetError::Internal)?,
        category: row
            .try_get("category")
            .map_err(|_| AppAssetError::Internal)?,
        tags: tags.0,
        version_no: row
            .try_get("version_no")
            .map_err(|_| AppAssetError::Internal)?,
        approved_at: row
            .try_get("approved_at")
            .map_err(|_| AppAssetError::Internal)?,
        quality_overall_score: row
            .try_get("quality_overall_score")
            .map_err(|_| AppAssetError::Internal)?,
    })
}

fn listing_status_as_str(v: &ListingStatus) -> &'static str {
    match v {
        ListingStatus::Draft => "draft",
        ListingStatus::Active => "active",
        ListingStatus::Paused => "paused",
        ListingStatus::Archived => "archived",
        ListingStatus::ForceUnlisted => "force_unlisted",
    }
}

fn listing_visibility_as_str(v: &ListingVisibility) -> &'static str {
    match v {
        ListingVisibility::Private => "private",
        ListingVisibility::Unlisted => "unlisted",
        ListingVisibility::Public => "public",
    }
}

fn sales_plan_status_as_str(v: &SalesPlanStatus) -> &'static str {
    match v {
        SalesPlanStatus::Draft => "draft",
        SalesPlanStatus::Active => "active",
        SalesPlanStatus::Paused => "paused",
        SalesPlanStatus::Archived => "archived",
    }
}

fn parse_price_amount_decimal(value: &str) -> AppAssetResult<Decimal> {
    let amount = value
        .parse::<Decimal>()
        .map_err(|_| AppAssetError::InvalidInput("invalid price_amount".to_string()))?;
    if amount.is_sign_negative() {
        return Err(AppAssetError::InvalidInput(
            "price_amount must be >= 0".to_string(),
        ));
    }
    Ok(amount)
}

fn decimal_to_price_string(value: Decimal) -> String {
    value.normalize().to_string()
}

fn billing_model_as_str(v: &BillingModel) -> &'static str {
    match v {
        BillingModel::OneTime => "one_time",
        BillingModel::Subscription => "subscription",
        BillingModel::UsageBased => "usage_based",
    }
}

fn license_scope_as_str(v: &LicenseScope) -> &'static str {
    match v {
        LicenseScope::DownloadOnce => "download_once",
        LicenseScope::TimeLimited => "time_limited",
        LicenseScope::ApiSubscription => "api_subscription",
        LicenseScope::UsageBased => "usage_based",
        LicenseScope::Hybrid => "hybrid",
    }
}

fn delivery_mode_as_str(v: &DeliveryMode) -> &'static str {
    match v {
        DeliveryMode::Download => "download",
        DeliveryMode::Api => "api",
        DeliveryMode::DownloadAndApi => "download_and_api",
    }
}

fn validate_listing_transition(from: ListingStatus, to: ListingStatus) -> AppAssetResult<()> {
    let ok = matches!(
        (from, to),
        (ListingStatus::Draft, ListingStatus::Active)
            | (ListingStatus::Draft, ListingStatus::Archived)
            | (ListingStatus::Active, ListingStatus::Paused)
            | (ListingStatus::Active, ListingStatus::Archived)
            | (ListingStatus::Active, ListingStatus::ForceUnlisted)
            | (ListingStatus::Paused, ListingStatus::Active)
            | (ListingStatus::Paused, ListingStatus::Archived)
            | (ListingStatus::Paused, ListingStatus::ForceUnlisted)
            | (ListingStatus::ForceUnlisted, ListingStatus::Paused)
    );
    if ok {
        Ok(())
    } else {
        Err(AppAssetError::Unprocessable(
            "invalid listing status transition".to_string(),
        ))
    }
}

fn validate_sales_plan_transition(
    from: SalesPlanStatus,
    to: SalesPlanStatus,
) -> AppAssetResult<()> {
    let ok = matches!(
        (from, to),
        (SalesPlanStatus::Draft, SalesPlanStatus::Active)
            | (SalesPlanStatus::Draft, SalesPlanStatus::Archived)
            | (SalesPlanStatus::Active, SalesPlanStatus::Paused)
            | (SalesPlanStatus::Active, SalesPlanStatus::Archived)
            | (SalesPlanStatus::Paused, SalesPlanStatus::Active)
            | (SalesPlanStatus::Paused, SalesPlanStatus::Archived)
    );
    if ok {
        Ok(())
    } else {
        Err(AppAssetError::Unprocessable(
            "invalid sales plan status transition".to_string(),
        ))
    }
}

fn row_to_listing_summary(row: &sqlx::postgres::PgRow) -> AppAssetResult<ListingSummary> {
    let tags: Vec<String> = row.try_get("tags").map_err(|_| AppAssetError::Internal)?;
    Ok(ListingSummary {
        id: row.try_get("id").map_err(|_| AppAssetError::Internal)?,
        seller_id: row
            .try_get("seller_id")
            .map_err(|_| AppAssetError::Internal)?,
        asset_id: row
            .try_get("asset_id")
            .map_err(|_| AppAssetError::Internal)?,
        asset_version_id: row
            .try_get("asset_version_id")
            .map_err(|_| AppAssetError::Internal)?,
        title: row.try_get("title").map_err(|_| AppAssetError::Internal)?,
        slug: row.try_get("slug").map_err(|_| AppAssetError::Internal)?,
        summary: row
            .try_get("summary")
            .map_err(|_| AppAssetError::Internal)?,
        description: row
            .try_get("description")
            .map_err(|_| AppAssetError::Internal)?,
        visibility: row
            .try_get("visibility")
            .map_err(|_| AppAssetError::Internal)?,
        status: row.try_get("status").map_err(|_| AppAssetError::Internal)?,
        category_id: row
            .try_get("category_id")
            .map_err(|_| AppAssetError::Internal)?,
        tags,
        content_hash: row
            .try_get("content_hash")
            .map_err(|_| AppAssetError::Internal)?,
        metadata_hash: row
            .try_get("metadata_hash")
            .map_err(|_| AppAssetError::Internal)?,
        quality_report_hash: row
            .try_get("quality_report_hash")
            .map_err(|_| AppAssetError::Internal)?,
        published_at: row
            .try_get("published_at")
            .map_err(|_| AppAssetError::Internal)?,
        paused_at: row
            .try_get("paused_at")
            .map_err(|_| AppAssetError::Internal)?,
        archived_at: row
            .try_get("archived_at")
            .map_err(|_| AppAssetError::Internal)?,
        force_unlisted_at: row
            .try_get("force_unlisted_at")
            .map_err(|_| AppAssetError::Internal)?,
        force_unlisted_by: row
            .try_get("force_unlisted_by")
            .map_err(|_| AppAssetError::Internal)?,
        force_unlisted_reason: row
            .try_get("force_unlisted_reason")
            .map_err(|_| AppAssetError::Internal)?,
        created_at: row
            .try_get("created_at")
            .map_err(|_| AppAssetError::Internal)?,
        updated_at: row
            .try_get("updated_at")
            .map_err(|_| AppAssetError::Internal)?,
    })
}

fn row_to_sales_plan_summary(row: &sqlx::postgres::PgRow) -> AppAssetResult<SalesPlanSummary> {
    Ok(SalesPlanSummary {
        id: row.try_get("id").map_err(|_| AppAssetError::Internal)?,
        listing_id: row
            .try_get("listing_id")
            .map_err(|_| AppAssetError::Internal)?,
        seller_id: row
            .try_get("seller_id")
            .map_err(|_| AppAssetError::Internal)?,
        asset_id: row
            .try_get("asset_id")
            .map_err(|_| AppAssetError::Internal)?,
        asset_version_id: row
            .try_get("asset_version_id")
            .map_err(|_| AppAssetError::Internal)?,
        name: row.try_get("name").map_err(|_| AppAssetError::Internal)?,
        description: row
            .try_get("description")
            .map_err(|_| AppAssetError::Internal)?,
        status: row.try_get("status").map_err(|_| AppAssetError::Internal)?,
        billing_model: row
            .try_get("billing_model")
            .map_err(|_| AppAssetError::Internal)?,
        license_scope: row
            .try_get("license_scope")
            .map_err(|_| AppAssetError::Internal)?,
        delivery_mode: row
            .try_get("delivery_mode")
            .map_err(|_| AppAssetError::Internal)?,
        currency: row
            .try_get("currency")
            .map_err(|_| AppAssetError::Internal)?,
        price_amount: decimal_to_price_string(
            row.try_get("price_amount")
                .map_err(|_| AppAssetError::Internal)?,
        ),
        valid_days: row
            .try_get("valid_days")
            .map_err(|_| AppAssetError::Internal)?,
        download_limit: row
            .try_get("download_limit")
            .map_err(|_| AppAssetError::Internal)?,
        api_call_limit: row
            .try_get("api_call_limit")
            .map_err(|_| AppAssetError::Internal)?,
        api_rate_limit_per_minute: row
            .try_get("api_rate_limit_per_minute")
            .map_err(|_| AppAssetError::Internal)?,
        min_purchase_quantity: row
            .try_get("min_purchase_quantity")
            .map_err(|_| AppAssetError::Internal)?,
        max_purchase_quantity: row
            .try_get("max_purchase_quantity")
            .map_err(|_| AppAssetError::Internal)?,
        terms: row.try_get("terms").map_err(|_| AppAssetError::Internal)?,
        active_version_no: row
            .try_get("active_version_no")
            .map_err(|_| AppAssetError::Internal)?,
        active_version_id: row
            .try_get("active_version_id")
            .map_err(|_| AppAssetError::Internal)?,
        activated_at: row
            .try_get("activated_at")
            .map_err(|_| AppAssetError::Internal)?,
        paused_at: row
            .try_get("paused_at")
            .map_err(|_| AppAssetError::Internal)?,
        archived_at: row
            .try_get("archived_at")
            .map_err(|_| AppAssetError::Internal)?,
        created_at: row
            .try_get("created_at")
            .map_err(|_| AppAssetError::Internal)?,
        updated_at: row
            .try_get("updated_at")
            .map_err(|_| AppAssetError::Internal)?,
    })
}

fn row_to_listing_event_summary(
    row: &sqlx::postgres::PgRow,
) -> AppAssetResult<ListingEventSummary> {
    Ok(ListingEventSummary {
        id: row.try_get("id").map_err(|_| AppAssetError::Internal)?,
        listing_id: row
            .try_get("listing_id")
            .map_err(|_| AppAssetError::Internal)?,
        sales_plan_id: row
            .try_get("sales_plan_id")
            .map_err(|_| AppAssetError::Internal)?,
        actor_id: row
            .try_get("actor_id")
            .map_err(|_| AppAssetError::Internal)?,
        actor_role: row
            .try_get("actor_role")
            .map_err(|_| AppAssetError::Internal)?,
        action: row.try_get("action").map_err(|_| AppAssetError::Internal)?,
        from_status: row
            .try_get("from_status")
            .map_err(|_| AppAssetError::Internal)?,
        to_status: row
            .try_get("to_status")
            .map_err(|_| AppAssetError::Internal)?,
        comment: row
            .try_get("comment")
            .map_err(|_| AppAssetError::Internal)?,
        metadata: row
            .try_get("metadata")
            .map_err(|_| AppAssetError::Internal)?,
        created_at: row
            .try_get("created_at")
            .map_err(|_| AppAssetError::Internal)?,
    })
}

#[async_trait]
impl AssetRepository for SqlxAuthRepositories {
    async fn create_asset(&self, input: NewAssetInput) -> AppAssetResult<AssetSummary> {
        let row = sqlx::query(
            r#"
            INSERT INTO data_assets (
                id, owner_user_id, title, slug, description, category, tags, visibility, status, created_at, updated_at
            ) VALUES ($1, $2, $3, $4, $5, $6, $7, 'private', 'draft', NOW(), NOW())
            RETURNING *
            "#,
        )
        .bind(Uuid::now_v7())
        .bind(input.owner_user_id)
        .bind(input.title)
        .bind(input.slug)
        .bind(input.description)
        .bind(input.category)
        .bind(sqlx::types::Json(input.tags))
        .fetch_one(&self.pool)
        .await
        .map_err(map_asset_error)?;
        row_to_asset_summary(&row)
    }

    async fn list_assets_by_owner(&self, owner_user_id: Uuid) -> AppAssetResult<Vec<AssetSummary>> {
        let rows = sqlx::query(
            "SELECT * FROM data_assets WHERE owner_user_id=$1 AND deleted_at IS NULL ORDER BY created_at DESC",
        )
        .bind(owner_user_id)
        .fetch_all(&self.pool)
        .await
        .map_err(map_asset_error)?;
        rows.iter().map(row_to_asset_summary).collect()
    }

    async fn get_asset_by_owner(
        &self,
        owner_user_id: Uuid,
        asset_id: Uuid,
    ) -> AppAssetResult<Option<AssetSummary>> {
        let row = sqlx::query(
            "SELECT * FROM data_assets WHERE id=$1 AND owner_user_id=$2 AND deleted_at IS NULL LIMIT 1",
        )
        .bind(asset_id)
        .bind(owner_user_id)
        .fetch_optional(&self.pool)
        .await
        .map_err(map_asset_error)?;
        row.as_ref().map(row_to_asset_summary).transpose()
    }

    async fn get_asset_by_slug_public(
        &self,
        slug: &str,
    ) -> AppAssetResult<Option<PublicAssetSummary>> {
        let row = sqlx::query(
            r#"
            SELECT
                a.id, a.slug, a.title, a.description, a.category, a.tags,
                v.version_no,
                a.approved_at AS approved_at,
                qp.overall_score::double precision AS quality_overall_score
            FROM data_assets a
            LEFT JOIN data_asset_versions v ON v.id = a.current_version_id
            LEFT JOIN data_quality_profiles qp ON qp.asset_id = a.id AND qp.version_id = v.id
            WHERE a.slug = $1
              AND a.status = 'approved'
              AND a.visibility = 'public'
            LIMIT 1
            "#,
        )
        .bind(slug)
        .fetch_optional(&self.pool)
        .await
        .map_err(map_asset_error)?;
        row.as_ref().map(row_to_public_asset_summary).transpose()
    }

    async fn update_asset(
        &self,
        owner_user_id: Uuid,
        asset_id: Uuid,
        title: Option<String>,
        description: Option<String>,
        category: Option<String>,
        tags: Option<Vec<String>>,
    ) -> AppAssetResult<Option<AssetSummary>> {
        let row = sqlx::query(
            r#"
            UPDATE data_assets
            SET
                title = COALESCE($3, title),
                description = COALESCE($4, description),
                category = COALESCE($5, category),
                tags = COALESCE($6, tags),
                updated_at = NOW()
            WHERE id = $1 AND owner_user_id = $2 AND deleted_at IS NULL
            RETURNING *
            "#,
        )
        .bind(asset_id)
        .bind(owner_user_id)
        .bind(title)
        .bind(description)
        .bind(category)
        .bind(tags.map(sqlx::types::Json))
        .fetch_optional(&self.pool)
        .await
        .map_err(map_asset_error)?;
        row.as_ref().map(row_to_asset_summary).transpose()
    }

    async fn create_version(
        &self,
        input: NewAssetVersionInput,
    ) -> AppAssetResult<AssetVersionSummary> {
        let mut tx = self.pool.begin().await.map_err(map_asset_error)?;
        let version_no: i32 = sqlx::query_scalar(
            "SELECT COALESCE(MAX(version_no), 0) + 1 FROM data_asset_versions WHERE asset_id = $1",
        )
        .bind(input.asset_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(map_asset_error)?;

        let row = sqlx::query(
            r#"
            INSERT INTO data_asset_versions (
                id, asset_id, version_no, version_label, status, created_by, created_at, updated_at
            ) VALUES ($1, $2, $3, $4, 'draft', $5, NOW(), NOW())
            RETURNING *
            "#,
        )
        .bind(Uuid::now_v7())
        .bind(input.asset_id)
        .bind(version_no)
        .bind(input.version_label)
        .bind(input.created_by)
        .fetch_one(&mut *tx)
        .await
        .map_err(map_asset_error)?;

        sqlx::query(
            "UPDATE data_assets SET current_version_id = $2, status='uploading', updated_at=NOW() WHERE id = $1",
        )
        .bind(input.asset_id)
        .bind(row.try_get::<Uuid, _>("id").map_err(|_| AppAssetError::Internal)?)
        .execute(&mut *tx)
        .await
        .map_err(map_asset_error)?;

        tx.commit().await.map_err(map_asset_error)?;
        row_to_version_summary(&row)
    }

    async fn list_versions(
        &self,
        owner_user_id: Uuid,
        asset_id: Uuid,
    ) -> AppAssetResult<Vec<AssetVersionSummary>> {
        let rows = sqlx::query(
            r#"
            SELECT v.*
            FROM data_asset_versions v
            JOIN data_assets a ON a.id = v.asset_id
            WHERE v.asset_id = $1 AND a.owner_user_id = $2 AND a.deleted_at IS NULL
            ORDER BY v.version_no DESC
            "#,
        )
        .bind(asset_id)
        .bind(owner_user_id)
        .fetch_all(&self.pool)
        .await
        .map_err(map_asset_error)?;
        rows.iter().map(row_to_version_summary).collect()
    }

    async fn get_version(
        &self,
        owner_user_id: Uuid,
        asset_id: Uuid,
        version_id: Uuid,
    ) -> AppAssetResult<Option<AssetVersionSummary>> {
        let row = sqlx::query(
            r#"
            SELECT v.*
            FROM data_asset_versions v
            JOIN data_assets a ON a.id = v.asset_id
            WHERE v.id = $1 AND v.asset_id = $2 AND a.owner_user_id = $3 AND a.deleted_at IS NULL
            LIMIT 1
            "#,
        )
        .bind(version_id)
        .bind(asset_id)
        .bind(owner_user_id)
        .fetch_optional(&self.pool)
        .await
        .map_err(map_asset_error)?;
        row.as_ref().map(row_to_version_summary).transpose()
    }

    async fn create_file_for_upload(
        &self,
        input: NewAssetFileInput,
    ) -> AppAssetResult<AssetFileSummary> {
        let row = sqlx::query(
            r#"
            INSERT INTO data_asset_files (
                id, asset_id, version_id, owner_user_id,
                original_filename, safe_filename, file_ext, declared_mime, file_role,
                minio_bucket, minio_object_key, upload_status, ingestion_status, created_at
            ) VALUES (
                $1, $2, $3, $4,
                $5, $6, $7, $8, $9,
                $10, $11, 'pending', 'not_started', NOW()
            )
            RETURNING *
            "#,
        )
        .bind(input.file_id)
        .bind(input.asset_id)
        .bind(input.version_id)
        .bind(input.owner_user_id)
        .bind(input.original_filename)
        .bind(input.safe_filename)
        .bind(input.file_ext)
        .bind(input.declared_mime)
        .bind(input.file_role)
        .bind(input.minio_bucket)
        .bind(input.minio_object_key)
        .fetch_one(&self.pool)
        .await
        .map_err(map_asset_error)?;
        row_to_file_summary(&row)
    }

    async fn get_file_by_owner(
        &self,
        owner_user_id: Uuid,
        asset_id: Uuid,
        version_id: Uuid,
        file_id: Uuid,
    ) -> AppAssetResult<Option<AssetFileSummary>> {
        let row = sqlx::query(
            r#"
            SELECT f.*
            FROM data_asset_files f
            JOIN data_assets a ON a.id = f.asset_id
            WHERE f.id=$1 AND f.asset_id=$2 AND f.version_id=$3
              AND a.owner_user_id=$4 AND a.deleted_at IS NULL
            LIMIT 1
            "#,
        )
        .bind(file_id)
        .bind(asset_id)
        .bind(version_id)
        .bind(owner_user_id)
        .fetch_optional(&self.pool)
        .await
        .map_err(map_asset_error)?;
        row.as_ref().map(row_to_file_summary).transpose()
    }

    async fn complete_file(
        &self,
        owner_user_id: Uuid,
        input: CompleteAssetFileInput,
    ) -> AppAssetResult<Option<AssetFileSummary>> {
        let mut tx = self.pool.begin().await.map_err(map_asset_error)?;
        let row = sqlx::query(
            r#"
            UPDATE data_asset_files f
            SET
                minio_etag = COALESCE($2, f.minio_etag),
                size_bytes = $3,
                sha256 = $4,
                blake3 = $5,
                detected_mime = COALESCE($6, f.detected_mime),
                detected_format = COALESCE($7, f.detected_format),
                upload_status = 'completed',
                uploaded_at = COALESCE(f.uploaded_at, NOW()),
                completed_at = COALESCE(f.completed_at, NOW())
            FROM data_assets a
            WHERE f.id = $1
              AND a.id = f.asset_id
              AND a.owner_user_id = $8
            RETURNING f.*
            "#,
        )
        .bind(input.file_id)
        .bind(input.etag)
        .bind(input.size_bytes)
        .bind(input.sha256)
        .bind(input.blake3)
        .bind(input.detected_mime)
        .bind(input.detected_format)
        .bind(owner_user_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(map_asset_error)?;
        let file = row.as_ref().map(row_to_file_summary).transpose()?;
        if let Some(updated) = &file {
            let subject = format!("hermes.{}.file.uploaded.v1", self.nats_environment);
            let payload = serde_json::to_value(domain_assets::DataAssetFileUploadedV1 {
                file_id: updated.id,
                asset_id: updated.asset_id,
                version_id: updated.version_id,
                owner_user_id: updated.owner_user_id,
                minio_bucket: updated.minio_bucket.clone(),
                minio_object_key: updated.minio_object_key.clone(),
                minio_etag: updated.minio_etag.clone(),
                sha256: updated.sha256.clone(),
            })
            .unwrap_or_default();
            sqlx::query(
                r#"
                INSERT INTO outbox_events (
                    id, event_type, event_version, subject, aggregate_type, aggregate_id, actor_user_id,
                    payload, metadata, status, max_attempts, next_attempt_at, occurred_at, created_at, updated_at
                )
                VALUES (
                    $1, 'DataAssetFileUploaded', 1, $2, 'data_asset', $3, $4,
                    $5, '{}'::jsonb, 'pending', 10, NOW(), NOW(), NOW(), NOW()
                )
                "#,
            )
            .bind(Uuid::now_v7())
            .bind(subject)
            .bind(updated.asset_id)
            .bind(updated.owner_user_id)
            .bind(payload)
            .execute(&mut *tx)
            .await
            .map_err(map_asset_error)?;
        }
        tx.commit().await.map_err(map_asset_error)?;
        Ok(file)
    }

    async fn list_files(
        &self,
        owner_user_id: Uuid,
        asset_id: Uuid,
        version_id: Uuid,
    ) -> AppAssetResult<Vec<AssetFileSummary>> {
        let rows = sqlx::query(
            r#"
            SELECT f.*
            FROM data_asset_files f
            JOIN data_assets a ON a.id = f.asset_id
            WHERE f.asset_id=$1 AND f.version_id=$2
              AND a.owner_user_id=$3 AND a.deleted_at IS NULL
            ORDER BY f.created_at DESC
            "#,
        )
        .bind(asset_id)
        .bind(version_id)
        .bind(owner_user_id)
        .fetch_all(&self.pool)
        .await
        .map_err(map_asset_error)?;
        rows.iter().map(row_to_file_summary).collect()
    }

    async fn list_ingestion_jobs(
        &self,
        owner_user_id: Uuid,
        asset_id: Uuid,
        version_id: Uuid,
    ) -> AppAssetResult<Vec<IngestionJobSummary>> {
        let rows = sqlx::query(
            r#"
            SELECT j.*
            FROM data_ingestion_jobs j
            JOIN data_assets a ON a.id = j.asset_id
            WHERE j.asset_id=$1 AND j.version_id=$2
              AND a.owner_user_id=$3 AND a.deleted_at IS NULL
            ORDER BY j.created_at DESC
            "#,
        )
        .bind(asset_id)
        .bind(version_id)
        .bind(owner_user_id)
        .fetch_all(&self.pool)
        .await
        .map_err(map_asset_error)?;
        rows.iter().map(row_to_job_summary).collect()
    }

    async fn list_tables(
        &self,
        owner_user_id: Uuid,
        asset_id: Uuid,
        version_id: Uuid,
    ) -> AppAssetResult<Vec<TableSummary>> {
        let rows = sqlx::query(
            r#"
            SELECT t.*
            FROM data_asset_tables t
            JOIN data_assets a ON a.id = t.asset_id
            WHERE t.asset_id=$1 AND t.version_id=$2
              AND a.owner_user_id=$3 AND a.deleted_at IS NULL
            ORDER BY t.table_name ASC
            "#,
        )
        .bind(asset_id)
        .bind(version_id)
        .bind(owner_user_id)
        .fetch_all(&self.pool)
        .await
        .map_err(map_asset_error)?;
        rows.iter().map(row_to_table_summary).collect()
    }

    async fn get_table(
        &self,
        owner_user_id: Uuid,
        asset_id: Uuid,
        version_id: Uuid,
        table_id: Uuid,
    ) -> AppAssetResult<Option<TableSummary>> {
        let row = sqlx::query(
            r#"
            SELECT t.*
            FROM data_asset_tables t
            JOIN data_assets a ON a.id = t.asset_id
            WHERE t.id=$1 AND t.asset_id=$2 AND t.version_id=$3
              AND a.owner_user_id=$4 AND a.deleted_at IS NULL
            LIMIT 1
            "#,
        )
        .bind(table_id)
        .bind(asset_id)
        .bind(version_id)
        .bind(owner_user_id)
        .fetch_optional(&self.pool)
        .await
        .map_err(map_asset_error)?;
        row.as_ref().map(row_to_table_summary).transpose()
    }

    async fn get_quality_profile(
        &self,
        owner_user_id: Uuid,
        asset_id: Uuid,
        version_id: Uuid,
    ) -> AppAssetResult<Option<QualityProfileSummary>> {
        let row = sqlx::query(
            r#"
            SELECT
                qp.id,
                qp.table_id,
                qp.row_count,
                qp.column_count,
                qp.file_count,
                qp.parquet_size_bytes,
                qp.raw_size_bytes,
                qp.completeness_score::double precision AS completeness_score,
                qp.uniqueness_score::double precision AS uniqueness_score,
                qp.validity_score::double precision AS validity_score,
                qp.consistency_score::double precision AS consistency_score,
                qp.overall_score::double precision AS overall_score,
                qp.profile_json,
                qp.generated_at
            FROM data_quality_profiles qp
            JOIN data_assets a ON a.id = qp.asset_id
            WHERE qp.asset_id=$1 AND qp.version_id=$2
              AND a.owner_user_id=$3 AND a.deleted_at IS NULL
            ORDER BY qp.generated_at DESC
            LIMIT 1
            "#,
        )
        .bind(asset_id)
        .bind(version_id)
        .bind(owner_user_id)
        .fetch_optional(&self.pool)
        .await
        .map_err(map_asset_error)?;
        row.as_ref().map(row_to_profile_summary).transpose()
    }

    async fn submit_review(
        &self,
        owner_user_id: Uuid,
        asset_id: Uuid,
        version_id: Uuid,
        idempotency_key: Option<String>,
        request_id: Option<String>,
        correlation_id: Option<String>,
    ) -> AppAssetResult<ReviewRecordSummary> {
        let mut tx = self.pool.begin().await.map_err(map_asset_error)?;
        let asset_row = sqlx::query(
            r#"
            SELECT id, owner_user_id, status, review_version
            FROM data_assets
            WHERE id = $1 AND deleted_at IS NULL
            FOR UPDATE
            "#,
        )
        .bind(asset_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(map_asset_error)?
        .ok_or(AppAssetError::NotFound)?;
        let asset_owner: Uuid = asset_row
            .try_get("owner_user_id")
            .map_err(|_| AppAssetError::Internal)?;
        if asset_owner != owner_user_id {
            return Err(AppAssetError::Forbidden);
        }
        let asset_status: String = asset_row
            .try_get("status")
            .map_err(|_| AppAssetError::Internal)?;
        if !matches!(
            asset_status.as_str(),
            "profile_ready" | "changes_requested" | "rejected"
        ) {
            return Err(AppAssetError::Unprocessable(format!(
                "asset status cannot submit review: {asset_status}"
            )));
        }
        let idempotency_key = idempotency_key
            .map(|k| k.trim().to_string())
            .filter(|k| !k.is_empty());
        let request_id = request_id
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty());
        let correlation_id = correlation_id
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
            .or_else(|| request_id.clone());
        if let Some(ref idempotency_key) = idempotency_key {
            let existing = sqlx::query(
                r#"
                SELECT
                    id,
                    asset_id,
                    asset_version_id AS version_id,
                    COALESCE(reviewer_id, submitted_by) AS reviewer_user_id,
                    status AS review_status,
                    decision_reason AS review_comment,
                    decision_reason AS rejection_reason,
                    submitted_at,
                    decided_at AS reviewed_at,
                    created_at
                FROM asset_review_requests
                WHERE seller_id=$1 AND asset_id=$2 AND idempotency_key=$3
                ORDER BY created_at DESC
                LIMIT 1
                "#,
            )
            .bind(owner_user_id)
            .bind(asset_id)
            .bind(idempotency_key)
            .fetch_optional(&mut *tx)
            .await
            .map_err(map_asset_error)?;
            if let Some(existing) = existing {
                tx.commit().await.map_err(map_asset_error)?;
                return row_to_review_summary(&existing);
            }
        }

        let version_row = sqlx::query(
            r#"
            SELECT id, asset_id, status, schema_fingerprint, content_fingerprint
            FROM data_asset_versions
            WHERE id = $1 AND asset_id = $2
            LIMIT 1
            "#,
        )
        .bind(version_id)
        .bind(asset_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(map_asset_error)?
        .ok_or(AppAssetError::NotFound)?;
        let version_status: String = version_row
            .try_get("status")
            .map_err(|_| AppAssetError::Internal)?;
        if !matches!(
            version_status.as_str(),
            "profile_ready" | "changes_requested" | "rejected"
        ) {
            return Err(AppAssetError::Unprocessable(format!(
                "version status cannot submit review: {version_status}"
            )));
        }

        let source_file_ready_count: i64 = sqlx::query_scalar(
            r#"
            SELECT COUNT(1)::bigint
            FROM data_asset_files
            WHERE asset_id = $1
              AND version_id = $2
              AND file_role = 'source'
              AND upload_status = 'completed'
              AND ingestion_status = 'profiled'
              AND sha256 IS NOT NULL
            "#,
        )
        .bind(asset_id)
        .bind(version_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(map_asset_error)?;
        if source_file_ready_count <= 0 {
            return Err(AppAssetError::Unprocessable(
                "at least one profiled source file with hash is required".to_string(),
            ));
        }

        let has_quality_profile: bool = sqlx::query_scalar(
            r#"
            SELECT EXISTS(
                SELECT 1
                FROM data_quality_profiles
                WHERE asset_id = $1 AND version_id = $2
            )
            "#,
        )
        .bind(asset_id)
        .bind(version_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(map_asset_error)?;
        if !has_quality_profile {
            return Err(AppAssetError::Unprocessable(
                "quality profile not ready".to_string(),
            ));
        }

        let active_exists: bool = sqlx::query_scalar(
            r#"
            SELECT EXISTS(
                SELECT 1
                FROM asset_review_requests
                WHERE asset_id = $1
                  AND status IN ('pending_review', 'in_review')
            )
            "#,
        )
        .bind(asset_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(map_asset_error)?;
        if active_exists {
            return Err(AppAssetError::Conflict(
                "active review request already exists".to_string(),
            ));
        }

        let review_round: i32 = sqlx::query_scalar(
            "SELECT COALESCE(MAX(review_round), 0) + 1 FROM asset_review_requests WHERE asset_id = $1",
        )
        .bind(asset_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(map_asset_error)?;
        let review_request_id = Uuid::now_v7();

        let schema_fingerprint: Option<String> = version_row
            .try_get("schema_fingerprint")
            .map_err(|_| AppAssetError::Internal)?;
        let content_fingerprint: Option<String> = version_row
            .try_get("content_fingerprint")
            .map_err(|_| AppAssetError::Internal)?;
        let request_hash = format!(
            "{:x}",
            Sha256::digest(
                format!(
                    "{}:{}:{}:{}:{}",
                    review_request_id, asset_id, version_id, owner_user_id, review_round
                )
                .as_bytes()
            )
        );
        let quality_snapshot = serde_json::json!({
            "has_quality_profile": true
        });
        let asset_snapshot = serde_json::json!({
            "asset_id": asset_id,
            "asset_status": asset_status,
            "version_id": version_id,
            "version_status": version_status
        });

        let row = sqlx::query(
            r#"
            INSERT INTO asset_review_requests (
                id, asset_id, asset_version_id, seller_id, review_round, status,
                submitted_by, submitted_at, asset_snapshot, quality_snapshot,
                content_hash, metadata_hash, request_hash, idempotency_key, created_at, updated_at
            )
            VALUES (
                $1, $2, $3, $4, $5, 'pending_review',
                $4, NOW(), $6, $7,
                $8, $9, $10, $11, NOW(), NOW()
            )
            RETURNING id, asset_id, asset_version_id AS version_id, COALESCE(reviewer_id, submitted_by) AS reviewer_user_id,
                      status AS review_status, decision_reason AS review_comment, decision_reason AS rejection_reason,
                      submitted_at, decided_at AS reviewed_at, created_at
            "#,
        )
        .bind(review_request_id)
        .bind(asset_id)
        .bind(version_id)
        .bind(owner_user_id)
        .bind(review_round)
        .bind(asset_snapshot)
        .bind(quality_snapshot)
        .bind(content_fingerprint)
        .bind(schema_fingerprint)
        .bind(request_hash.clone())
        .bind(idempotency_key)
        .fetch_one(&mut *tx)
        .await
        .map_err(map_asset_error)?;

        let review_event_hash = format!(
            "{:x}",
            Sha256::digest(
                format!(
                    "{}:{}:{}:{}:{}",
                    review_request_id, owner_user_id, "submitted", review_round, request_hash
                )
                .as_bytes()
            )
        );
        sqlx::query(
            r#"
            INSERT INTO asset_review_events (
                id, review_request_id, asset_id, asset_version_id, actor_id, actor_role, action,
                from_status, to_status, comment, metadata, event_hash, correlation_id, request_id, created_at
            ) VALUES (
                $1, $2, $3, $4, $5, 'seller', $6,
                $7, 'pending_review', NULL, '{}'::jsonb, $8, $9, $10, NOW()
            )
            "#,
        )
        .bind(Uuid::now_v7())
        .bind(review_request_id)
        .bind(asset_id)
        .bind(version_id)
        .bind(owner_user_id)
        .bind(if review_round > 1 {
            "resubmitted"
        } else {
            "submitted"
        })
        .bind(asset_status.clone())
        .bind(review_event_hash)
        .bind(optional_uuid_from_string(&correlation_id))
        .bind(optional_uuid_from_string(&request_id))
        .execute(&mut *tx)
        .await
        .map_err(map_asset_error)?;

        sqlx::query(
            r#"
            UPDATE data_assets
            SET status='pending_review',
                review_status='pending_review',
                current_review_request_id=$2,
                submitted_for_review_at=NOW(),
                review_version=review_version + 1,
                updated_at=NOW()
            WHERE id=$1
            "#,
        )
        .bind(asset_id)
        .bind(review_request_id)
        .execute(&mut *tx)
        .await
        .map_err(map_asset_error)?;

        sqlx::query(
            "UPDATE data_asset_versions SET status='pending_review', updated_at=NOW() WHERE id=$1 AND asset_id=$2",
        )
        .bind(version_id)
        .bind(asset_id)
        .execute(&mut *tx)
        .await
        .map_err(map_asset_error)?;

        let audit_payload = serde_json::json!({
            "asset_id": asset_id,
            "asset_version_id": version_id,
            "review_request_id": review_request_id,
            "from_status": asset_status,
            "to_status": "pending_review",
            "decision_reason": null,
            "review_round": review_round,
            "actor_id": owner_user_id,
            "actor_role": "seller"
        });
        let audit_hash = format!(
            "{:x}",
            Sha256::digest(
                format!(
                    "{}:{}:{}:{}",
                    review_request_id, owner_user_id, "asset.review.submitted", review_round
                )
                .as_bytes()
            )
        );
        sqlx::query(
            r#"
            INSERT INTO audit_logs (
                id, actor_user_id, actor_role, action, resource_type, resource_id,
                request_id, correlation_id, payload, event_hash, created_at
            ) VALUES (
                $1, $2, 'seller', 'asset.review.submitted', 'asset_review', $3,
                $4, $5, $6, $7, NOW()
            )
            "#,
        )
        .bind(Uuid::now_v7())
        .bind(owner_user_id)
        .bind(review_request_id)
        .bind(request_id.clone())
        .bind(correlation_id.clone())
        .bind(audit_payload)
        .bind(audit_hash)
        .execute(&mut *tx)
        .await
        .map_err(map_asset_error)?;

        let subject = format!("hermes.{}.asset.review.requested.v1", self.nats_environment);
        let payload = serde_json::json!({
            "review_request_id": review_request_id,
            "asset_id": asset_id,
            "asset_version_id": version_id,
            "seller_id": owner_user_id,
            "reviewer_id": serde_json::Value::Null,
            "status": "pending_review",
            "decision_reason": serde_json::Value::Null,
            "review_round": review_round
        });
        sqlx::query(
            r#"
            INSERT INTO outbox_events (
                id, event_type, event_version, subject, aggregate_type, aggregate_id, actor_user_id,
                correlation_id, causation_id, payload, metadata, status, max_attempts, next_attempt_at, occurred_at, created_at, updated_at
            )
            VALUES (
                $1, 'asset.review.requested.v1', 1, $2, 'asset_review', $3, $4,
                $5, $6, $7, '{}'::jsonb, 'pending', 10, NOW(), NOW(), NOW(), NOW()
            )
            "#,
        )
        .bind(Uuid::now_v7())
        .bind(subject)
        .bind(review_request_id)
        .bind(owner_user_id)
        .bind(correlation_id)
        .bind(optional_uuid_from_string(&request_id))
        .bind(payload)
        .execute(&mut *tx)
        .await
        .map_err(map_asset_error)?;

        tx.commit().await.map_err(map_asset_error)?;
        row_to_review_summary(&row)
    }

    async fn list_review_queue(&self) -> AppAssetResult<Vec<ReviewRecordSummary>> {
        let rows = sqlx::query(
            r#"
            SELECT
                id,
                asset_id,
                asset_version_id AS version_id,
                COALESCE(reviewer_id, submitted_by) AS reviewer_user_id,
                status AS review_status,
                decision_reason AS review_comment,
                decision_reason AS rejection_reason,
                submitted_at,
                decided_at AS reviewed_at,
                created_at
            FROM asset_review_requests
            WHERE status = 'pending_review'
            ORDER BY submitted_at ASC
            "#,
        )
        .fetch_all(&self.pool)
        .await
        .map_err(map_asset_error)?;
        rows.iter().map(row_to_review_summary).collect()
    }

    async fn get_review_record(
        &self,
        asset_id: Uuid,
        version_id: Uuid,
    ) -> AppAssetResult<Option<ReviewRecordSummary>> {
        let row = sqlx::query(
            r#"
            SELECT
                id,
                asset_id,
                asset_version_id AS version_id,
                COALESCE(reviewer_id, submitted_by) AS reviewer_user_id,
                status AS review_status,
                decision_reason AS review_comment,
                decision_reason AS rejection_reason,
                submitted_at,
                decided_at AS reviewed_at,
                created_at
            FROM asset_review_requests
            WHERE asset_id=$1 AND asset_version_id=$2
            ORDER BY created_at DESC
            LIMIT 1
            "#,
        )
        .bind(asset_id)
        .bind(version_id)
        .fetch_optional(&self.pool)
        .await
        .map_err(map_asset_error)?;
        row.as_ref().map(row_to_review_summary).transpose()
    }

    async fn get_review_record_by_request_id(
        &self,
        review_request_id: Uuid,
    ) -> AppAssetResult<Option<ReviewRecordSummary>> {
        let row = sqlx::query(
            r#"
            SELECT
                id,
                asset_id,
                asset_version_id AS version_id,
                COALESCE(reviewer_id, submitted_by) AS reviewer_user_id,
                status AS review_status,
                decision_reason AS review_comment,
                decision_reason AS rejection_reason,
                submitted_at,
                decided_at AS reviewed_at,
                created_at
            FROM asset_review_requests
            WHERE id=$1
            LIMIT 1
            "#,
        )
        .bind(review_request_id)
        .fetch_optional(&self.pool)
        .await
        .map_err(map_asset_error)?;
        row.as_ref().map(row_to_review_summary).transpose()
    }

    async fn start_review(
        &self,
        reviewer_user_id: Uuid,
        asset_id: Uuid,
        version_id: Uuid,
        request_id: Option<String>,
        correlation_id: Option<String>,
    ) -> AppAssetResult<Option<ReviewRecordSummary>> {
        let request_id = request_id
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty());
        let correlation_id = correlation_id
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
            .or_else(|| request_id.clone());
        let mut tx = self.pool.begin().await.map_err(map_asset_error)?;

        let mut row = sqlx::query(
            r#"
            UPDATE asset_review_requests
            SET reviewer_id = COALESCE(reviewer_id, $1),
                status = 'in_review',
                assigned_at = COALESCE(assigned_at, NOW()),
                started_at = COALESCE(started_at, NOW()),
                updated_at = NOW()
            WHERE asset_id = $2
              AND asset_version_id = $3
              AND status = 'pending_review'
            RETURNING
                id, asset_id, asset_version_id AS version_id, seller_id,
                COALESCE(reviewer_id, submitted_by) AS reviewer_user_id,
                status AS review_status, decision_reason AS review_comment,
                decision_reason AS rejection_reason, submitted_at,
                decided_at AS reviewed_at, created_at, review_round
            "#,
        )
        .bind(reviewer_user_id)
        .bind(asset_id)
        .bind(version_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(map_asset_error)?;

        if let Some(ref review_row) = row {
            let review_request_id: Uuid = review_row
                .try_get("id")
                .map_err(|_| AppAssetError::Internal)?;
            let review_round: i32 = review_row
                .try_get("review_round")
                .map_err(|_| AppAssetError::Internal)?;

            sqlx::query(
                r#"
                UPDATE data_assets
                SET review_status = 'in_review',
                    updated_at = NOW()
                WHERE id = $1
                "#,
            )
            .bind(asset_id)
            .execute(&mut *tx)
            .await
            .map_err(map_asset_error)?;

            let event_hash = format!(
                "{:x}",
                Sha256::digest(
                    format!(
                        "{}:{}:{}:{}",
                        review_request_id, reviewer_user_id, "started", review_round
                    )
                    .as_bytes()
                )
            );
            sqlx::query(
                r#"
                INSERT INTO asset_review_events (
                    id, review_request_id, asset_id, asset_version_id, actor_id, actor_role, action,
                    from_status, to_status, comment, metadata, event_hash, correlation_id, request_id, created_at
                ) VALUES (
                    $1, $2, $3, $4, $5, 'admin', 'started',
                    'pending_review', 'in_review', NULL, '{}'::jsonb, $6, $7, $8, NOW()
                )
                ON CONFLICT (event_hash) DO NOTHING
                "#,
            )
            .bind(Uuid::now_v7())
            .bind(review_request_id)
            .bind(asset_id)
            .bind(version_id)
            .bind(reviewer_user_id)
            .bind(event_hash.clone())
            .bind(optional_uuid_from_string(&correlation_id))
            .bind(optional_uuid_from_string(&request_id))
            .execute(&mut *tx)
            .await
            .map_err(map_asset_error)?;

            let audit_payload = serde_json::json!({
                "asset_id": asset_id,
                "asset_version_id": version_id,
                "review_request_id": review_request_id,
                "from_status": "pending_review",
                "to_status": "in_review",
                "review_round": review_round,
                "actor_id": reviewer_user_id,
                "actor_role": "admin"
            });
            sqlx::query(
                r#"
                INSERT INTO audit_logs (
                    id, actor_user_id, actor_role, action, resource_type, resource_id,
                    request_id, correlation_id, payload, event_hash, created_at
                ) VALUES (
                    $1, $2, 'admin', 'asset.review.started', 'asset_review', $3,
                    $4, $5, $6, $7, NOW()
                )
                ON CONFLICT (event_hash) DO NOTHING
                "#,
            )
            .bind(Uuid::now_v7())
            .bind(reviewer_user_id)
            .bind(review_request_id)
            .bind(request_id.clone())
            .bind(correlation_id.clone())
            .bind(audit_payload)
            .bind(event_hash)
            .execute(&mut *tx)
            .await
            .map_err(map_asset_error)?;
        } else {
            row = sqlx::query(
                r#"
                SELECT
                    id, asset_id, asset_version_id AS version_id, seller_id,
                    COALESCE(reviewer_id, submitted_by) AS reviewer_user_id,
                    status AS review_status, decision_reason AS review_comment,
                    decision_reason AS rejection_reason, submitted_at,
                    decided_at AS reviewed_at, created_at, review_round
                FROM asset_review_requests
                WHERE asset_id = $1
                  AND asset_version_id = $2
                  AND status IN ('pending_review', 'in_review')
                ORDER BY created_at DESC
                LIMIT 1
                "#,
            )
            .bind(asset_id)
            .bind(version_id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(map_asset_error)?;
        }

        tx.commit().await.map_err(map_asset_error)?;
        row.as_ref().map(row_to_review_summary).transpose()
    }

    async fn approve_review(
        &self,
        reviewer_user_id: Uuid,
        asset_id: Uuid,
        version_id: Uuid,
        comment: Option<String>,
        request_id: Option<String>,
        correlation_id: Option<String>,
    ) -> AppAssetResult<Option<ReviewRecordSummary>> {
        let request_id = request_id
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty());
        let correlation_id = correlation_id
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
            .or_else(|| request_id.clone());
        let mut tx = self.pool.begin().await.map_err(map_asset_error)?;
        let active = sqlx::query(
            r#"
            SELECT id, seller_id, status, review_round
            FROM asset_review_requests
            WHERE asset_id=$1
              AND asset_version_id=$2
              AND status IN ('pending_review', 'in_review')
            ORDER BY created_at DESC
            LIMIT 1
            FOR UPDATE
            "#,
        )
        .bind(asset_id)
        .bind(version_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(map_asset_error)?;

        let Some(active) = active else {
            tx.commit().await.map_err(map_asset_error)?;
            return Ok(None);
        };
        let review_request_id: Uuid = active.try_get("id").map_err(|_| AppAssetError::Internal)?;
        let seller_id: Uuid = active
            .try_get("seller_id")
            .map_err(|_| AppAssetError::Internal)?;
        let review_round: i32 = active
            .try_get("review_round")
            .map_err(|_| AppAssetError::Internal)?;
        let from_status: String = active
            .try_get("status")
            .map_err(|_| AppAssetError::Internal)?;

        let row = sqlx::query(
            r#"
            UPDATE asset_review_requests
            SET reviewer_id=$1,
                status='approved',
                decision_reason=$2,
                decided_at=NOW(),
                updated_at=NOW()
            WHERE id=$3
            RETURNING
                id, asset_id, asset_version_id AS version_id, COALESCE(reviewer_id, submitted_by) AS reviewer_user_id,
                status AS review_status, decision_reason AS review_comment, decision_reason AS rejection_reason,
                submitted_at, decided_at AS reviewed_at, created_at
            "#,
        )
        .bind(reviewer_user_id)
        .bind(comment.clone())
        .bind(review_request_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(map_asset_error)?;

        {
            sqlx::query("UPDATE data_assets SET status='approved', review_status='approved', approved_at=NOW(), visibility='public', updated_at=NOW() WHERE id=$1")
                .bind(asset_id)
                .execute(&mut *tx)
                .await
                .map_err(map_asset_error)?;
            sqlx::query("UPDATE data_asset_versions SET status='approved', updated_at=NOW() WHERE id=$1 AND asset_id=$2")
                .bind(version_id)
                .bind(asset_id)
                .execute(&mut *tx)
                .await
                .map_err(map_asset_error)?;

            let event_hash = format!(
                "{:x}",
                Sha256::digest(
                    format!(
                        "{}:{}:{}:{}",
                        review_request_id, reviewer_user_id, "approved", review_round
                    )
                    .as_bytes()
                )
            );
            sqlx::query(
                r#"
                INSERT INTO asset_review_events (
                    id, review_request_id, asset_id, asset_version_id, actor_id, actor_role, action,
                    from_status, to_status, comment, metadata, event_hash, correlation_id, request_id, created_at
                ) VALUES (
                    $1, $2, $3, $4, $5, 'admin', 'approved',
                    $6, 'approved', $7, '{}'::jsonb, $8, $9, $10, NOW()
                )
                "#,
            )
            .bind(Uuid::now_v7())
            .bind(review_request_id)
            .bind(asset_id)
            .bind(version_id)
            .bind(reviewer_user_id)
            .bind(from_status.clone())
            .bind(comment.clone())
            .bind(event_hash)
            .bind(optional_uuid_from_string(&correlation_id))
            .bind(optional_uuid_from_string(&request_id))
            .execute(&mut *tx)
            .await
            .map_err(map_asset_error)?;

            let audit_payload = serde_json::json!({
                "asset_id": asset_id,
                "asset_version_id": version_id,
                "review_request_id": review_request_id,
                "from_status": from_status,
                "to_status": "approved",
                "decision_reason": comment,
                "review_round": review_round,
                "actor_id": reviewer_user_id,
                "actor_role": "admin"
            });
            let audit_hash = format!(
                "{:x}",
                Sha256::digest(
                    format!(
                        "{}:{}:{}:{}",
                        review_request_id, reviewer_user_id, "asset.review.approved", review_round
                    )
                    .as_bytes()
                )
            );
            sqlx::query(
                r#"
                INSERT INTO audit_logs (
                    id, actor_user_id, actor_role, action, resource_type, resource_id,
                    request_id, correlation_id, payload, event_hash, created_at
                ) VALUES (
                    $1, $2, 'admin', 'asset.review.approved', 'asset_review', $3,
                    $4, $5, $6, $7, NOW()
                )
                "#,
            )
            .bind(Uuid::now_v7())
            .bind(reviewer_user_id)
            .bind(review_request_id)
            .bind(request_id.clone())
            .bind(correlation_id.clone())
            .bind(audit_payload)
            .bind(audit_hash)
            .execute(&mut *tx)
            .await
            .map_err(map_asset_error)?;

            let subject = format!("hermes.{}.asset.review.approved.v1", self.nats_environment);
            let payload = serde_json::json!({
                "review_request_id": review_request_id,
                "asset_id": asset_id,
                "asset_version_id": version_id,
                "seller_id": seller_id,
                "reviewer_id": reviewer_user_id,
                "status": "approved",
                "decision_reason": comment,
                "review_round": review_round
            });
            sqlx::query(
                r#"
                INSERT INTO outbox_events (
                    id, event_type, event_version, subject, aggregate_type, aggregate_id, actor_user_id,
                    correlation_id, causation_id, payload, metadata, status, max_attempts, next_attempt_at, occurred_at, created_at, updated_at
                )
                VALUES (
                    $1, 'asset.review.approved.v1', 1, $2, 'asset_review', $3, $4,
                    $5, $6, $7, '{}'::jsonb, 'pending', 10, NOW(), NOW(), NOW(), NOW()
                )
                "#,
            )
            .bind(Uuid::now_v7())
            .bind(subject)
            .bind(review_request_id)
            .bind(reviewer_user_id)
            .bind(correlation_id.clone())
            .bind(optional_uuid_from_string(&request_id))
            .bind(payload)
            .execute(&mut *tx)
            .await
            .map_err(map_asset_error)?;
        }
        tx.commit().await.map_err(map_asset_error)?;
        row_to_review_summary(&row).map(Some)
    }

    async fn reject_review(
        &self,
        reviewer_user_id: Uuid,
        asset_id: Uuid,
        version_id: Uuid,
        comment: Option<String>,
        rejection_reason: String,
        request_id: Option<String>,
        correlation_id: Option<String>,
    ) -> AppAssetResult<Option<ReviewRecordSummary>> {
        let request_id = request_id
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty());
        let correlation_id = correlation_id
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
            .or_else(|| request_id.clone());
        let mut tx = self.pool.begin().await.map_err(map_asset_error)?;
        let active = sqlx::query(
            r#"
            SELECT id, seller_id, status, review_round
            FROM asset_review_requests
            WHERE asset_id=$1
              AND asset_version_id=$2
              AND status IN ('pending_review', 'in_review')
            ORDER BY created_at DESC
            LIMIT 1
            FOR UPDATE
            "#,
        )
        .bind(asset_id)
        .bind(version_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(map_asset_error)?;

        let Some(active) = active else {
            tx.commit().await.map_err(map_asset_error)?;
            return Ok(None);
        };
        let review_request_id: Uuid = active.try_get("id").map_err(|_| AppAssetError::Internal)?;
        let review_round: i32 = active
            .try_get("review_round")
            .map_err(|_| AppAssetError::Internal)?;
        let seller_id: Uuid = active
            .try_get("seller_id")
            .map_err(|_| AppAssetError::Internal)?;
        let from_status: String = active
            .try_get("status")
            .map_err(|_| AppAssetError::Internal)?;

        let row = sqlx::query(
            r#"
            UPDATE asset_review_requests
            SET reviewer_id=$1,
                status='rejected',
                decision_reason=$2,
                decided_at=NOW(),
                updated_at=NOW()
            WHERE id=$3
            RETURNING
                id, asset_id, asset_version_id AS version_id, COALESCE(reviewer_id, submitted_by) AS reviewer_user_id,
                status AS review_status, decision_reason AS review_comment, decision_reason AS rejection_reason,
                submitted_at, decided_at AS reviewed_at, created_at
            "#,
        )
        .bind(reviewer_user_id)
        .bind(rejection_reason.clone())
        .bind(review_request_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(map_asset_error)?;

        {
            sqlx::query("UPDATE data_assets SET status='rejected', review_status='rejected', rejected_at=NOW(), updated_at=NOW() WHERE id=$1")
                .bind(asset_id)
                .execute(&mut *tx)
                .await
                .map_err(map_asset_error)?;
            sqlx::query("UPDATE data_asset_versions SET status='rejected', updated_at=NOW() WHERE id=$1 AND asset_id=$2")
                .bind(version_id)
                .bind(asset_id)
                .execute(&mut *tx)
                .await
                .map_err(map_asset_error)?;
            let event_hash = format!(
                "{:x}",
                Sha256::digest(
                    format!(
                        "{}:{}:{}:{}",
                        review_request_id, reviewer_user_id, "rejected", review_round
                    )
                    .as_bytes()
                )
            );
            sqlx::query(
                r#"
                INSERT INTO asset_review_events (
                    id, review_request_id, asset_id, asset_version_id, actor_id, actor_role, action,
                    from_status, to_status, comment, metadata, event_hash, correlation_id, request_id, created_at
                ) VALUES (
                    $1, $2, $3, $4, $5, 'admin', 'rejected',
                    $6, 'rejected', $7, '{}'::jsonb, $8, $9, $10, NOW()
                )
                "#,
            )
            .bind(Uuid::now_v7())
            .bind(review_request_id)
            .bind(asset_id)
            .bind(version_id)
            .bind(reviewer_user_id)
            .bind(from_status.clone())
            .bind(comment.clone())
            .bind(event_hash)
            .bind(optional_uuid_from_string(&correlation_id))
            .bind(optional_uuid_from_string(&request_id))
            .execute(&mut *tx)
            .await
            .map_err(map_asset_error)?;

            let audit_payload = serde_json::json!({
                "asset_id": asset_id,
                "asset_version_id": version_id,
                "review_request_id": review_request_id,
                "from_status": from_status,
                "to_status": "rejected",
                "decision_reason": rejection_reason,
                "review_round": review_round,
                "actor_id": reviewer_user_id,
                "actor_role": "admin"
            });
            let audit_hash = format!(
                "{:x}",
                Sha256::digest(
                    format!(
                        "{}:{}:{}:{}",
                        review_request_id, reviewer_user_id, "asset.review.rejected", review_round
                    )
                    .as_bytes()
                )
            );
            sqlx::query(
                r#"
                INSERT INTO audit_logs (
                    id, actor_user_id, actor_role, action, resource_type, resource_id,
                    request_id, correlation_id, payload, event_hash, created_at
                ) VALUES (
                    $1, $2, 'admin', 'asset.review.rejected', 'asset_review', $3,
                    $4, $5, $6, $7, NOW()
                )
                "#,
            )
            .bind(Uuid::now_v7())
            .bind(reviewer_user_id)
            .bind(review_request_id)
            .bind(request_id.clone())
            .bind(correlation_id.clone())
            .bind(audit_payload)
            .bind(audit_hash)
            .execute(&mut *tx)
            .await
            .map_err(map_asset_error)?;

            let subject = format!("hermes.{}.asset.review.rejected.v1", self.nats_environment);
            let payload = serde_json::json!({
                "review_request_id": review_request_id,
                "asset_id": asset_id,
                "asset_version_id": version_id,
                "seller_id": seller_id,
                "reviewer_id": reviewer_user_id,
                "status": "rejected",
                "decision_reason": rejection_reason,
                "review_round": review_round
            });
            sqlx::query(
                r#"
                INSERT INTO outbox_events (
                    id, event_type, event_version, subject, aggregate_type, aggregate_id, actor_user_id,
                    correlation_id, causation_id, payload, metadata, status, max_attempts, next_attempt_at, occurred_at, created_at, updated_at
                )
                VALUES (
                    $1, 'asset.review.rejected.v1', 1, $2, 'asset_review', $3, $4,
                    $5, $6, $7, '{}'::jsonb, 'pending', 10, NOW(), NOW(), NOW(), NOW()
                )
                "#,
            )
            .bind(Uuid::now_v7())
            .bind(subject)
            .bind(review_request_id)
            .bind(reviewer_user_id)
            .bind(correlation_id.clone())
            .bind(optional_uuid_from_string(&request_id))
            .bind(payload)
            .execute(&mut *tx)
            .await
            .map_err(map_asset_error)?;
        }

        tx.commit().await.map_err(map_asset_error)?;
        row_to_review_summary(&row).map(Some)
    }

    async fn request_changes_review(
        &self,
        reviewer_user_id: Uuid,
        asset_id: Uuid,
        version_id: Uuid,
        comment: Option<String>,
        reason: Option<String>,
        change_requirements: Vec<ChangeRequirementItem>,
        request_id: Option<String>,
        correlation_id: Option<String>,
    ) -> AppAssetResult<Option<ReviewRecordSummary>> {
        let comment = normalize_optional_non_empty(comment);
        let reason = normalize_optional_non_empty(reason);
        let effective_reason = derive_change_decision_reason(reason.clone(), comment.clone());
        let requirements_payload = build_change_requirements_payload(reason, &change_requirements);
        let request_id = request_id
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty());
        let correlation_id = correlation_id
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
            .or_else(|| request_id.clone());
        let mut tx = self.pool.begin().await.map_err(map_asset_error)?;
        let active = sqlx::query(
            r#"
            SELECT id, seller_id, status, review_round
            FROM asset_review_requests
            WHERE asset_id=$1
              AND asset_version_id=$2
              AND status IN ('pending_review', 'in_review')
            ORDER BY created_at DESC
            LIMIT 1
            FOR UPDATE
            "#,
        )
        .bind(asset_id)
        .bind(version_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(map_asset_error)?;

        let Some(active) = active else {
            tx.commit().await.map_err(map_asset_error)?;
            return Ok(None);
        };
        let review_request_id: Uuid = active.try_get("id").map_err(|_| AppAssetError::Internal)?;
        let review_round: i32 = active
            .try_get("review_round")
            .map_err(|_| AppAssetError::Internal)?;
        let seller_id: Uuid = active
            .try_get("seller_id")
            .map_err(|_| AppAssetError::Internal)?;
        let from_status: String = active
            .try_get("status")
            .map_err(|_| AppAssetError::Internal)?;

        let row = sqlx::query(
            r#"
            UPDATE asset_review_requests
            SET reviewer_id=$1,
                status='changes_requested',
                decision_reason=$2,
                change_requirements=$3,
                decided_at=NOW(),
                updated_at=NOW()
            WHERE id=$4
            RETURNING
                id, asset_id, asset_version_id AS version_id, COALESCE(reviewer_id, submitted_by) AS reviewer_user_id,
                status AS review_status, decision_reason AS review_comment, decision_reason AS rejection_reason,
                submitted_at, decided_at AS reviewed_at, created_at
            "#,
        )
        .bind(reviewer_user_id)
        .bind(effective_reason.clone())
        .bind(requirements_payload.clone())
        .bind(review_request_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(map_asset_error)?;

        {
            sqlx::query("UPDATE data_assets SET status='changes_requested', review_status='changes_requested', updated_at=NOW() WHERE id=$1")
                .bind(asset_id)
                .execute(&mut *tx)
                .await
                .map_err(map_asset_error)?;
            sqlx::query("UPDATE data_asset_versions SET status='changes_requested', updated_at=NOW() WHERE id=$1 AND asset_id=$2")
                .bind(version_id)
                .bind(asset_id)
                .execute(&mut *tx)
                .await
                .map_err(map_asset_error)?;
            let event_hash = format!(
                "{:x}",
                Sha256::digest(
                    format!(
                        "{}:{}:{}:{}",
                        review_request_id, reviewer_user_id, "changes_requested", review_round
                    )
                    .as_bytes()
                )
            );
            sqlx::query(
                r#"
                INSERT INTO asset_review_events (
                    id, review_request_id, asset_id, asset_version_id, actor_id, actor_role, action,
                    from_status, to_status, comment, metadata, event_hash, correlation_id, request_id, created_at
                ) VALUES (
                    $1, $2, $3, $4, $5, 'admin', 'changes_requested',
                    $6, 'changes_requested', $7, '{}'::jsonb, $8, $9, $10, NOW()
                )
                "#,
            )
            .bind(Uuid::now_v7())
            .bind(review_request_id)
            .bind(asset_id)
            .bind(version_id)
            .bind(reviewer_user_id)
            .bind(from_status.clone())
            .bind(comment.clone())
            .bind(event_hash)
            .bind(optional_uuid_from_string(&correlation_id))
            .bind(optional_uuid_from_string(&request_id))
            .execute(&mut *tx)
            .await
            .map_err(map_asset_error)?;

            let audit_payload = serde_json::json!({
                "asset_id": asset_id,
                "asset_version_id": version_id,
                "review_request_id": review_request_id,
                "from_status": from_status,
                "to_status": "changes_requested",
                "decision_reason": effective_reason,
                "change_requirements": requirements_payload,
                "review_round": review_round,
                "actor_id": reviewer_user_id,
                "actor_role": "admin"
            });
            let audit_hash = format!(
                "{:x}",
                Sha256::digest(
                    format!(
                        "{}:{}:{}:{}",
                        review_request_id,
                        reviewer_user_id,
                        "asset.review.changes_requested",
                        review_round
                    )
                    .as_bytes()
                )
            );
            sqlx::query(
                r#"
                INSERT INTO audit_logs (
                    id, actor_user_id, actor_role, action, resource_type, resource_id,
                    request_id, correlation_id, payload, event_hash, created_at
                ) VALUES (
                    $1, $2, 'admin', 'asset.review.changes_requested', 'asset_review', $3,
                    $4, $5, $6, $7, NOW()
                )
                "#,
            )
            .bind(Uuid::now_v7())
            .bind(reviewer_user_id)
            .bind(review_request_id)
            .bind(request_id.clone())
            .bind(correlation_id.clone())
            .bind(audit_payload)
            .bind(audit_hash)
            .execute(&mut *tx)
            .await
            .map_err(map_asset_error)?;

            let subject = format!(
                "hermes.{}.asset.review.changes_requested.v1",
                self.nats_environment
            );
            let payload = serde_json::json!({
                "review_request_id": review_request_id,
                "asset_id": asset_id,
                "asset_version_id": version_id,
                "seller_id": seller_id,
                "reviewer_id": reviewer_user_id,
                "status": "changes_requested",
                "decision_reason": effective_reason,
                "change_requirements": requirements_payload,
                "review_round": review_round
            });
            sqlx::query(
                r#"
                INSERT INTO outbox_events (
                    id, event_type, event_version, subject, aggregate_type, aggregate_id, actor_user_id,
                    correlation_id, causation_id, payload, metadata, status, max_attempts, next_attempt_at, occurred_at, created_at, updated_at
                )
                VALUES (
                    $1, 'asset.review.changes_requested.v1', 1, $2, 'asset_review', $3, $4,
                    $5, $6, $7, '{}'::jsonb, 'pending', 10, NOW(), NOW(), NOW(), NOW()
                )
                "#,
            )
            .bind(Uuid::now_v7())
            .bind(subject)
            .bind(review_request_id)
            .bind(reviewer_user_id)
            .bind(correlation_id.clone())
            .bind(optional_uuid_from_string(&request_id))
            .bind(payload)
            .execute(&mut *tx)
            .await
            .map_err(map_asset_error)?;
        }

        tx.commit().await.map_err(map_asset_error)?;
        row_to_review_summary(&row).map(Some)
    }

    async fn get_review_status(
        &self,
        owner_user_id: Uuid,
        asset_id: Uuid,
    ) -> AppAssetResult<Option<ReviewStatusSummary>> {
        let row = sqlx::query(
            r#"
            SELECT
                a.id AS asset_id,
                a.status AS asset_status,
                a.review_status AS review_status,
                a.review_version AS review_version,
                rr.id AS review_request_id,
                rr.status AS current_status,
                rr.review_round AS current_round,
                rr.submitted_at AS current_submitted_at,
                rr.reviewer_id AS current_reviewer_id,
                rr.decided_at AS current_decided_at,
                rr.decision_reason AS current_decision_reason
            FROM data_assets a
            LEFT JOIN asset_review_requests rr ON rr.id = a.current_review_request_id
            WHERE a.id = $1
              AND a.owner_user_id = $2
              AND a.deleted_at IS NULL
            LIMIT 1
            "#,
        )
        .bind(asset_id)
        .bind(owner_user_id)
        .fetch_optional(&self.pool)
        .await
        .map_err(map_asset_error)?;
        let Some(row) = row else {
            return Ok(None);
        };

        let current_review = row
            .try_get::<Option<Uuid>, _>("review_request_id")
            .map_err(|_| AppAssetError::Internal)?
            .map(|review_request_id| -> AppAssetResult<ReviewStatusCurrent> {
                Ok(ReviewStatusCurrent {
                    review_request_id,
                    status: row
                        .try_get("current_status")
                        .map_err(|_| AppAssetError::Internal)?,
                    review_round: row
                        .try_get("current_round")
                        .map_err(|_| AppAssetError::Internal)?,
                    submitted_at: row
                        .try_get("current_submitted_at")
                        .map_err(|_| AppAssetError::Internal)?,
                    reviewer_id: row
                        .try_get("current_reviewer_id")
                        .map_err(|_| AppAssetError::Internal)?,
                    decided_at: row
                        .try_get("current_decided_at")
                        .map_err(|_| AppAssetError::Internal)?,
                    decision_reason: row
                        .try_get("current_decision_reason")
                        .map_err(|_| AppAssetError::Internal)?,
                })
            })
            .transpose()?;

        Ok(Some(ReviewStatusSummary {
            asset_id: row
                .try_get("asset_id")
                .map_err(|_| AppAssetError::Internal)?,
            asset_status: row
                .try_get("asset_status")
                .map_err(|_| AppAssetError::Internal)?,
            review_status: row
                .try_get("review_status")
                .map_err(|_| AppAssetError::Internal)?,
            review_version: row
                .try_get("review_version")
                .map_err(|_| AppAssetError::Internal)?,
            current_review,
        }))
    }

    async fn list_review_history(
        &self,
        owner_user_id: Uuid,
        asset_id: Uuid,
    ) -> AppAssetResult<Vec<ReviewHistoryItem>> {
        let rows = sqlx::query(
            r#"
            SELECT
                rr.id AS review_request_id,
                rr.review_round,
                rr.status,
                rr.submitted_at,
                rr.decided_at,
                rr.decision_reason
            FROM asset_review_requests rr
            JOIN data_assets a ON a.id = rr.asset_id
            WHERE rr.asset_id = $1
              AND a.owner_user_id = $2
              AND a.deleted_at IS NULL
            ORDER BY rr.created_at DESC
            "#,
        )
        .bind(asset_id)
        .bind(owner_user_id)
        .fetch_all(&self.pool)
        .await
        .map_err(map_asset_error)?;
        rows.iter().map(row_to_review_history_item).collect()
    }

    async fn cancel_review(
        &self,
        owner_user_id: Uuid,
        asset_id: Uuid,
        request_id: Option<String>,
        correlation_id: Option<String>,
    ) -> AppAssetResult<Option<ReviewRecordSummary>> {
        let request_id = request_id
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty());
        let correlation_id = correlation_id
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
            .or_else(|| request_id.clone());
        let mut tx = self.pool.begin().await.map_err(map_asset_error)?;

        let review_row = sqlx::query(
            r#"
            SELECT id, asset_version_id, status, review_round
            FROM asset_review_requests
            WHERE asset_id=$1
              AND seller_id=$2
              AND status IN ('pending_review', 'in_review')
            ORDER BY created_at DESC
            LIMIT 1
            FOR UPDATE
            "#,
        )
        .bind(asset_id)
        .bind(owner_user_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(map_asset_error)?;
        let Some(review_row) = review_row else {
            tx.commit().await.map_err(map_asset_error)?;
            return Ok(None);
        };

        let review_request_id: Uuid = review_row
            .try_get("id")
            .map_err(|_| AppAssetError::Internal)?;
        let version_id: Uuid = review_row
            .try_get("asset_version_id")
            .map_err(|_| AppAssetError::Internal)?;
        let from_status: String = review_row
            .try_get("status")
            .map_err(|_| AppAssetError::Internal)?;
        let review_round: i32 = review_row
            .try_get("review_round")
            .map_err(|_| AppAssetError::Internal)?;

        let row = sqlx::query(
            r#"
            UPDATE asset_review_requests
            SET status='cancelled',
                decision_reason = COALESCE(decision_reason, 'cancelled by seller'),
                decided_at = NOW(),
                updated_at = NOW()
            WHERE id = $1
            RETURNING
                id, asset_id, asset_version_id AS version_id,
                COALESCE(reviewer_id, submitted_by) AS reviewer_user_id,
                status AS review_status, decision_reason AS review_comment,
                decision_reason AS rejection_reason, submitted_at,
                decided_at AS reviewed_at, created_at
            "#,
        )
        .bind(review_request_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(map_asset_error)?;

        if row.is_some() {
            sqlx::query(
                r#"
                UPDATE data_assets
                SET status = 'profile_ready',
                    review_status = 'cancelled',
                    current_review_request_id = NULL,
                    updated_at = NOW()
                WHERE id = $1
                "#,
            )
            .bind(asset_id)
            .execute(&mut *tx)
            .await
            .map_err(map_asset_error)?;

            sqlx::query(
                r#"
                UPDATE data_asset_versions
                SET status = 'profile_ready', updated_at = NOW()
                WHERE id = $1 AND asset_id = $2
                "#,
            )
            .bind(version_id)
            .bind(asset_id)
            .execute(&mut *tx)
            .await
            .map_err(map_asset_error)?;

            let event_hash = format!(
                "{:x}",
                Sha256::digest(
                    format!(
                        "{}:{}:{}:{}",
                        review_request_id, owner_user_id, "cancelled", review_round
                    )
                    .as_bytes()
                )
            );
            sqlx::query(
                r#"
                INSERT INTO asset_review_events (
                    id, review_request_id, asset_id, asset_version_id, actor_id, actor_role, action,
                    from_status, to_status, comment, metadata, event_hash, correlation_id, request_id, created_at
                ) VALUES (
                    $1, $2, $3, $4, $5, 'seller', 'cancelled',
                    $6, 'cancelled', NULL, '{}'::jsonb, $7, $8, $9, NOW()
                )
                "#,
            )
            .bind(Uuid::now_v7())
            .bind(review_request_id)
            .bind(asset_id)
            .bind(version_id)
            .bind(owner_user_id)
            .bind(from_status.clone())
            .bind(event_hash.clone())
            .bind(optional_uuid_from_string(&correlation_id))
            .bind(optional_uuid_from_string(&request_id))
            .execute(&mut *tx)
            .await
            .map_err(map_asset_error)?;

            let audit_payload = serde_json::json!({
                "asset_id": asset_id,
                "asset_version_id": version_id,
                "review_request_id": review_request_id,
                "from_status": from_status,
                "to_status": "cancelled",
                "review_round": review_round,
                "actor_id": owner_user_id,
                "actor_role": "seller"
            });
            let audit_hash = format!(
                "{:x}",
                Sha256::digest(
                    format!(
                        "{}:{}:{}:{}",
                        review_request_id, owner_user_id, "asset.review.cancelled", review_round
                    )
                    .as_bytes()
                )
            );
            sqlx::query(
                r#"
                INSERT INTO audit_logs (
                    id, actor_user_id, actor_role, action, resource_type, resource_id,
                    request_id, correlation_id, payload, event_hash, created_at
                ) VALUES (
                    $1, $2, 'seller', 'asset.review.cancelled', 'asset_review', $3,
                    $4, $5, $6, $7, NOW()
                )
                "#,
            )
            .bind(Uuid::now_v7())
            .bind(owner_user_id)
            .bind(review_request_id)
            .bind(request_id.clone())
            .bind(correlation_id.clone())
            .bind(audit_payload)
            .bind(audit_hash)
            .execute(&mut *tx)
            .await
            .map_err(map_asset_error)?;

            let subject = format!("hermes.{}.asset.review.cancelled.v1", self.nats_environment);
            let payload = serde_json::json!({
                "review_request_id": review_request_id,
                "asset_id": asset_id,
                "asset_version_id": version_id,
                "seller_id": owner_user_id,
                "reviewer_id": serde_json::Value::Null,
                "status": "cancelled",
                "decision_reason": "cancelled by seller",
                "review_round": review_round
            });
            sqlx::query(
                r#"
                INSERT INTO outbox_events (
                    id, event_type, event_version, subject, aggregate_type, aggregate_id, actor_user_id,
                    correlation_id, causation_id, payload, metadata, status, max_attempts, next_attempt_at, occurred_at, created_at, updated_at
                )
                VALUES (
                    $1, 'asset.review.cancelled.v1', 1, $2, 'asset_review', $3, $4,
                    $5, $6, $7, '{}'::jsonb, 'pending', 10, NOW(), NOW(), NOW(), NOW()
                )
                "#,
            )
            .bind(Uuid::now_v7())
            .bind(subject)
            .bind(review_request_id)
            .bind(owner_user_id)
            .bind(correlation_id)
            .bind(optional_uuid_from_string(&request_id))
            .bind(payload)
            .execute(&mut *tx)
            .await
            .map_err(map_asset_error)?;
        }

        tx.commit().await.map_err(map_asset_error)?;
        row.as_ref().map(row_to_review_summary).transpose()
    }

    async fn suspend_asset(
        &self,
        reviewer_user_id: Uuid,
        asset_id: Uuid,
        request_id: Option<String>,
        correlation_id: Option<String>,
    ) -> AppAssetResult<Option<AssetSummary>> {
        let request_id = request_id
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty());
        let correlation_id = correlation_id
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
            .or_else(|| request_id.clone());
        let mut tx = self.pool.begin().await.map_err(map_asset_error)?;
        let row = sqlx::query(
            "UPDATE data_assets SET status='suspended', updated_at=NOW() WHERE id=$1 RETURNING *",
        )
        .bind(asset_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(map_asset_error)?;
        let out = row.as_ref().map(row_to_asset_summary).transpose()?;
        if out.is_some() {
            let payload = serde_json::json!({
                "asset_id": asset_id,
                "reviewer_user_id": reviewer_user_id,
                "to_status": "suspended"
            });
            let audit_hash = format!(
                "{:x}",
                Sha256::digest(
                    format!("{}:{}:{}", asset_id, reviewer_user_id, "asset.suspended").as_bytes()
                )
            );
            sqlx::query(
                r#"
                INSERT INTO audit_logs (
                    id, actor_user_id, actor_role, action, resource_type, resource_id,
                    request_id, correlation_id, payload, event_hash, created_at
                ) VALUES (
                    $1, $2, 'admin', 'asset.suspended', 'asset', $3,
                    $4, $5, $6, $7, NOW()
                )
                ON CONFLICT (event_hash) DO NOTHING
                "#,
            )
            .bind(Uuid::now_v7())
            .bind(reviewer_user_id)
            .bind(asset_id)
            .bind(request_id.clone())
            .bind(correlation_id.clone())
            .bind(payload)
            .bind(audit_hash)
            .execute(&mut *tx)
            .await
            .map_err(map_asset_error)?;
        }
        tx.commit().await.map_err(map_asset_error)?;
        Ok(out)
    }

    async fn list_public_assets(&self) -> AppAssetResult<Vec<PublicAssetSummary>> {
        let rows = sqlx::query(
            r#"
            SELECT
                a.id, a.slug, a.title, a.description, a.category, a.tags,
                v.version_no,
                a.approved_at AS approved_at,
                qp.overall_score::double precision AS quality_overall_score
            FROM data_assets a
            LEFT JOIN data_asset_versions v ON v.id = a.current_version_id
            LEFT JOIN data_quality_profiles qp ON qp.asset_id = a.id AND qp.version_id = v.id
            WHERE a.status = 'approved'
              AND a.visibility = 'public'
            ORDER BY a.created_at DESC
            "#,
        )
        .fetch_all(&self.pool)
        .await
        .map_err(map_asset_error)?;
        rows.iter().map(row_to_public_asset_summary).collect()
    }

    async fn get_public_quality_summary(
        &self,
        slug: &str,
    ) -> AppAssetResult<Option<QualityProfileSummary>> {
        let row = sqlx::query(
            r#"
            SELECT
                qp.id,
                qp.table_id,
                qp.row_count,
                qp.column_count,
                qp.file_count,
                qp.parquet_size_bytes,
                qp.raw_size_bytes,
                qp.completeness_score::double precision AS completeness_score,
                qp.uniqueness_score::double precision AS uniqueness_score,
                qp.validity_score::double precision AS validity_score,
                qp.consistency_score::double precision AS consistency_score,
                qp.overall_score::double precision AS overall_score,
                qp.profile_json,
                qp.generated_at
            FROM data_quality_profiles qp
            JOIN data_assets a ON a.id = qp.asset_id
            JOIN data_asset_versions v ON v.id = a.current_version_id
            WHERE a.slug = $1 AND a.status='approved' AND a.visibility='public' AND qp.version_id=v.id
            ORDER BY qp.generated_at DESC
            LIMIT 1
            "#,
        )
        .bind(slug)
        .fetch_optional(&self.pool)
        .await
        .map_err(map_asset_error)?;
        row.as_ref().map(row_to_profile_summary).transpose()
    }

    async fn get_public_schema_summary(
        &self,
        slug: &str,
    ) -> AppAssetResult<Option<Vec<TableSummary>>> {
        let rows = sqlx::query(
            r#"
            SELECT t.*
            FROM data_asset_tables t
            JOIN data_assets a ON a.id = t.asset_id
            WHERE a.slug = $1 AND a.status='approved' AND a.visibility='public'
              AND t.version_id = a.current_version_id
            ORDER BY t.table_name ASC
            "#,
        )
        .bind(slug)
        .fetch_all(&self.pool)
        .await
        .map_err(map_asset_error)?;

        if rows.is_empty() {
            return Ok(None);
        }
        let mut out = Vec::with_capacity(rows.len());
        for row in &rows {
            out.push(row_to_table_summary(row)?);
        }
        Ok(Some(out))
    }

    async fn create_listing(
        &self,
        seller_user_id: Uuid,
        req: CreateListingRequest,
        idempotency_key: Option<String>,
        request_id: Option<String>,
        correlation_id: Option<String>,
    ) -> AppAssetResult<ListingSummary> {
        let idempotency_key = normalize_optional_non_empty(idempotency_key);
        if let Some(ref idem) = idempotency_key
            && let Some(row) = sqlx::query(
                "SELECT * FROM listings WHERE seller_id=$1 AND idempotency_key=$2 LIMIT 1",
            )
            .bind(seller_user_id)
            .bind(idem)
            .fetch_optional(&self.pool)
            .await
            .map_err(map_asset_error)?
        {
            return row_to_listing_summary(&row);
        }

        let request_id = normalize_optional_non_empty(request_id);
        let correlation_id =
            normalize_optional_non_empty(correlation_id).or_else(|| request_id.clone());
        let mut tx = self.pool.begin().await.map_err(map_asset_error)?;

        let asset_row = sqlx::query(
            r#"
            SELECT id, owner_user_id, status
            FROM data_assets
            WHERE id = $1 AND deleted_at IS NULL
            FOR UPDATE
            "#,
        )
        .bind(req.asset_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(map_asset_error)?
        .ok_or(AppAssetError::NotFound)?;
        let owner_user_id: Uuid = asset_row
            .try_get("owner_user_id")
            .map_err(|_| AppAssetError::Internal)?;
        if owner_user_id != seller_user_id {
            return Err(AppAssetError::Forbidden);
        }
        let asset_status: String = asset_row
            .try_get("status")
            .map_err(|_| AppAssetError::Internal)?;
        if asset_status != "approved" {
            return Err(AppAssetError::Unprocessable(
                "asset must be approved before listing".to_string(),
            ));
        }

        let version_row = sqlx::query(
            r#"
            SELECT id, status, content_fingerprint, schema_fingerprint, row_count, table_count
            FROM data_asset_versions
            WHERE id = $1 AND asset_id = $2
            LIMIT 1
            "#,
        )
        .bind(req.asset_version_id)
        .bind(req.asset_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(map_asset_error)?
        .ok_or(AppAssetError::NotFound)?;
        let version_status: String = version_row
            .try_get("status")
            .map_err(|_| AppAssetError::Internal)?;
        if version_status != "approved" {
            return Err(AppAssetError::Unprocessable(
                "asset version must be approved before listing".to_string(),
            ));
        }
        let version_content_hash: Option<String> = version_row
            .try_get("content_fingerprint")
            .map_err(|_| AppAssetError::Internal)?;
        let version_metadata_hash: Option<String> = version_row
            .try_get("schema_fingerprint")
            .map_err(|_| AppAssetError::Internal)?;
        let row_count: Option<i64> = version_row
            .try_get("row_count")
            .map_err(|_| AppAssetError::Internal)?;
        let field_count: Option<i32> = version_row
            .try_get("table_count")
            .map_err(|_| AppAssetError::Internal)?;

        let review_hashes = sqlx::query(
            r#"
            SELECT content_hash, metadata_hash, quality_report_hash
            FROM asset_review_requests
            WHERE asset_id = $1
              AND asset_version_id = $2
              AND status = 'approved'
            ORDER BY decided_at DESC NULLS LAST, created_at DESC
            LIMIT 1
            "#,
        )
        .bind(req.asset_id)
        .bind(req.asset_version_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(map_asset_error)?;

        let content_hash = review_hashes
            .as_ref()
            .and_then(|r| {
                r.try_get::<Option<String>, _>("content_hash")
                    .ok()
                    .flatten()
            })
            .or(version_content_hash)
            .ok_or(AppAssetError::Unprocessable(
                "asset version content hash is missing".to_string(),
            ))?;
        let metadata_hash = review_hashes
            .as_ref()
            .and_then(|r| {
                r.try_get::<Option<String>, _>("metadata_hash")
                    .ok()
                    .flatten()
            })
            .or(version_metadata_hash);
        let quality_report_hash = review_hashes.as_ref().and_then(|r| {
            r.try_get::<Option<String>, _>("quality_report_hash")
                .ok()
                .flatten()
        });

        let quality_score: Option<f64> = sqlx::query_scalar(
            r#"
            SELECT qp.overall_score::double precision
            FROM data_quality_profiles qp
            WHERE qp.asset_id = $1
              AND qp.version_id = $2
            ORDER BY qp.generated_at DESC
            LIMIT 1
            "#,
        )
        .bind(req.asset_id)
        .bind(req.asset_version_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(map_asset_error)?;

        let data_format: Option<String> = sqlx::query_scalar(
            r#"
            SELECT detected_format
            FROM data_asset_files
            WHERE asset_id = $1
              AND version_id = $2
              AND detected_format IS NOT NULL
            ORDER BY completed_at DESC NULLS LAST, created_at DESC
            LIMIT 1
            "#,
        )
        .bind(req.asset_id)
        .bind(req.asset_version_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(map_asset_error)?;

        let listing_id = Uuid::now_v7();
        let listing_row = sqlx::query(
            r#"
            INSERT INTO listings (
                id, seller_id, asset_id, asset_version_id, title, slug, summary, description,
                visibility, status, cover_object_key, category_id, tags, quality_score, data_format,
                row_count, field_count, sample_available, content_hash, metadata_hash, quality_report_hash,
                idempotency_key, created_by, created_at, updated_at
            ) VALUES (
                $1, $2, $3, $4, $5, $6, $7, $8,
                $9::listing_visibility, 'draft', $10, $11, $12, $13, $14,
                $15, $16, false, $17, $18, $19,
                $20, $21, NOW(), NOW()
            )
            RETURNING *
            "#,
        )
        .bind(listing_id)
        .bind(seller_user_id)
        .bind(req.asset_id)
        .bind(req.asset_version_id)
        .bind(req.title.trim())
        .bind(req.slug.trim())
        .bind(req.summary.trim())
        .bind(req.description.as_deref().map(str::trim))
        .bind(listing_visibility_as_str(&req.visibility))
        .bind(req.cover_object_key.as_deref().map(str::trim))
        .bind(req.category_id)
        .bind(&req.tags)
        .bind(quality_score)
        .bind(data_format)
        .bind(row_count)
        .bind(field_count)
        .bind(content_hash.clone())
        .bind(metadata_hash.clone())
        .bind(quality_report_hash.clone())
        .bind(idempotency_key)
        .bind(seller_user_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(map_asset_error)?;

        let event_hash = format!(
            "{:x}",
            Sha256::digest(
                format!(
                    "{listing_id}:{seller_user_id}:listing.created:{:?}",
                    request_id
                )
                .as_bytes()
            )
        );
        sqlx::query(
            r#"
            INSERT INTO listing_events (
                id, listing_id, sales_plan_id, actor_id, actor_role, action, from_status, to_status,
                comment, metadata, event_hash, request_id, correlation_id, created_at
            ) VALUES (
                $1, $2, NULL, $3, 'seller', 'listing.created', NULL, 'draft',
                NULL, '{}'::jsonb, $4, $5, $6, NOW()
            )
            "#,
        )
        .bind(Uuid::now_v7())
        .bind(listing_id)
        .bind(seller_user_id)
        .bind(event_hash.clone())
        .bind(optional_uuid_from_string(&request_id))
        .bind(optional_uuid_from_string(&correlation_id))
        .execute(&mut *tx)
        .await
        .map_err(map_asset_error)?;

        let audit_payload = serde_json::json!({
            "listing_id": listing_id,
            "sales_plan_id": serde_json::Value::Null,
            "sales_plan_version_id": serde_json::Value::Null,
            "asset_id": req.asset_id,
            "asset_version_id": req.asset_version_id,
            "from_status": serde_json::Value::Null,
            "to_status": "draft",
            "price_amount": serde_json::Value::Null,
            "currency": serde_json::Value::Null,
            "billing_model": serde_json::Value::Null,
            "license_scope": serde_json::Value::Null,
            "delivery_mode": serde_json::Value::Null,
            "request_id": request_id,
            "correlation_id": correlation_id,
        });
        let audit_hash = format!(
            "{:x}",
            Sha256::digest(
                format!(
                    "{listing_id}:{seller_user_id}:listing.created.audit:{:?}",
                    request_id
                )
                .as_bytes()
            )
        );
        sqlx::query(
            r#"
            INSERT INTO audit_logs (
                id, actor_user_id, actor_role, action, resource_type, resource_id,
                request_id, correlation_id, payload, event_hash, created_at
            ) VALUES (
                $1, $2, 'seller', 'listing.created', 'listing', $3,
                $4, $5, $6, $7, NOW()
            )
            "#,
        )
        .bind(Uuid::now_v7())
        .bind(seller_user_id)
        .bind(listing_id)
        .bind(request_id.clone())
        .bind(correlation_id.clone())
        .bind(audit_payload)
        .bind(audit_hash)
        .execute(&mut *tx)
        .await
        .map_err(map_asset_error)?;

        let outbox_payload = serde_json::json!({
            "event_id": Uuid::now_v7(),
            "event_type": "listing.created.v1",
            "schema_version": 1,
            "aggregate_type": "listing",
            "aggregate_id": listing_id,
            "actor_id": seller_user_id,
            "correlation_id": correlation_id,
            "causation_id": request_id,
            "occurred_at": OffsetDateTime::now_utc(),
            "payload": {
                "listing_id": listing_id,
                "seller_id": seller_user_id,
                "asset_id": req.asset_id,
                "asset_version_id": req.asset_version_id,
                "status": "draft",
                "visibility": listing_visibility_as_str(&req.visibility),
            }
        });
        let subject = format!("hermes.{}.listing.created.v1", self.nats_environment);
        sqlx::query(
            r#"
            INSERT INTO outbox_events (
                id, event_type, event_version, subject, aggregate_type, aggregate_id, actor_user_id,
                correlation_id, causation_id, payload, metadata, status, max_attempts, next_attempt_at, occurred_at, created_at, updated_at
            ) VALUES (
                $1, 'listing.created.v1', 1, $2, 'listing', $3, $4,
                $5, $6, $7, '{}'::jsonb, 'pending', 10, NOW(), NOW(), NOW(), NOW()
            )
            "#,
        )
        .bind(Uuid::now_v7())
        .bind(subject)
        .bind(listing_id)
        .bind(seller_user_id)
        .bind(correlation_id)
        .bind(optional_uuid_from_string(&request_id))
        .bind(outbox_payload)
        .execute(&mut *tx)
        .await
        .map_err(map_asset_error)?;

        tx.commit().await.map_err(map_asset_error)?;
        row_to_listing_summary(&listing_row)
    }

    async fn update_listing(
        &self,
        seller_user_id: Uuid,
        listing_id: Uuid,
        req: UpdateListingRequest,
        request_id: Option<String>,
        correlation_id: Option<String>,
    ) -> AppAssetResult<Option<ListingSummary>> {
        let request_id = normalize_optional_non_empty(request_id);
        let correlation_id =
            normalize_optional_non_empty(correlation_id).or_else(|| request_id.clone());
        let mut tx = self.pool.begin().await.map_err(map_asset_error)?;

        let current = sqlx::query("SELECT * FROM listings WHERE id = $1 FOR UPDATE")
            .bind(listing_id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(map_asset_error)?;
        let Some(current) = current else {
            tx.commit().await.map_err(map_asset_error)?;
            return Ok(None);
        };
        let seller_id: Uuid = current
            .try_get("seller_id")
            .map_err(|_| AppAssetError::Internal)?;
        if seller_id != seller_user_id {
            return Err(AppAssetError::Forbidden);
        }
        let from_status: ListingStatus = current
            .try_get("status")
            .map_err(|_| AppAssetError::Internal)?;
        if from_status == ListingStatus::Archived {
            return Err(AppAssetError::Unprocessable(
                "archived listing cannot be updated".to_string(),
            ));
        }

        let updated = sqlx::query(
            r#"
            UPDATE listings
            SET title = COALESCE($2, title),
                summary = COALESCE($3, summary),
                description = COALESCE($4, description),
                visibility = COALESCE($5::listing_visibility, visibility),
                category_id = COALESCE($6, category_id),
                tags = COALESCE($7, tags),
                cover_object_key = COALESCE($8, cover_object_key),
                updated_by = $9,
                updated_at = NOW(),
                version = version + 1
            WHERE id = $1
            RETURNING *
            "#,
        )
        .bind(listing_id)
        .bind(req.title.as_deref().map(str::trim))
        .bind(req.summary.as_deref().map(str::trim))
        .bind(req.description.as_deref().map(str::trim))
        .bind(
            req.visibility
                .map(|v: ListingVisibility| listing_visibility_as_str(&v)),
        )
        .bind(req.category_id)
        .bind(req.tags)
        .bind(req.cover_object_key.as_deref().map(str::trim))
        .bind(seller_user_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(map_asset_error)?;

        let listing = row_to_listing_summary(&updated)?;
        let event_hash = format!(
            "{:x}",
            Sha256::digest(
                format!(
                    "{listing_id}:{seller_user_id}:listing.updated:{:?}",
                    request_id
                )
                .as_bytes()
            )
        );
        sqlx::query(
            r#"
            INSERT INTO listing_events (
                id, listing_id, sales_plan_id, actor_id, actor_role, action, from_status, to_status,
                comment, metadata, event_hash, request_id, correlation_id, created_at
            ) VALUES (
                $1, $2, NULL, $3, 'seller', 'listing.updated', $4, $5,
                NULL, '{}'::jsonb, $6, $7, $8, NOW()
            )
            "#,
        )
        .bind(Uuid::now_v7())
        .bind(listing_id)
        .bind(seller_user_id)
        .bind(listing_status_as_str(&from_status))
        .bind(listing_status_as_str(&listing.status.clone()))
        .bind(event_hash.clone())
        .bind(optional_uuid_from_string(&request_id))
        .bind(optional_uuid_from_string(&correlation_id))
        .execute(&mut *tx)
        .await
        .map_err(map_asset_error)?;

        let audit_payload = serde_json::json!({
            "listing_id": listing_id,
            "sales_plan_id": serde_json::Value::Null,
            "sales_plan_version_id": serde_json::Value::Null,
            "asset_id": listing.asset_id,
            "asset_version_id": listing.asset_version_id,
            "from_status": listing_status_as_str(&from_status),
            "to_status": listing_status_as_str(&listing.status.clone()),
            "price_amount": serde_json::Value::Null,
            "currency": serde_json::Value::Null,
            "billing_model": serde_json::Value::Null,
            "license_scope": serde_json::Value::Null,
            "delivery_mode": serde_json::Value::Null,
            "request_id": request_id,
            "correlation_id": correlation_id,
        });
        let audit_hash = format!(
            "{:x}",
            Sha256::digest(
                format!(
                    "{listing_id}:{seller_user_id}:listing.updated.audit:{:?}",
                    request_id
                )
                .as_bytes()
            )
        );
        sqlx::query(
            r#"
            INSERT INTO audit_logs (
                id, actor_user_id, actor_role, action, resource_type, resource_id,
                request_id, correlation_id, payload, event_hash, created_at
            ) VALUES (
                $1, $2, 'seller', 'listing.updated', 'listing', $3,
                $4, $5, $6, $7, NOW()
            )
            "#,
        )
        .bind(Uuid::now_v7())
        .bind(seller_user_id)
        .bind(listing_id)
        .bind(request_id.clone())
        .bind(correlation_id.clone())
        .bind(audit_payload)
        .bind(audit_hash)
        .execute(&mut *tx)
        .await
        .map_err(map_asset_error)?;

        let outbox_payload = serde_json::json!({
            "event_id": Uuid::now_v7(),
            "event_type": "listing.updated.v1",
            "schema_version": 1,
            "aggregate_type": "listing",
            "aggregate_id": listing.id,
            "actor_id": seller_user_id,
            "correlation_id": correlation_id,
            "causation_id": request_id,
            "occurred_at": OffsetDateTime::now_utc(),
            "payload": {
                "listing_id": listing.id,
                "seller_id": listing.seller_id,
                "asset_id": listing.asset_id,
                "asset_version_id": listing.asset_version_id,
                "status": listing_status_as_str(&listing.status.clone()),
                "visibility": listing_visibility_as_str(&listing.visibility.clone()),
            }
        });
        sqlx::query(
            r#"
            INSERT INTO outbox_events (
                id, event_type, event_version, subject, aggregate_type, aggregate_id, actor_user_id,
                correlation_id, causation_id, payload, metadata, status, max_attempts, next_attempt_at, occurred_at, created_at, updated_at
            ) VALUES (
                $1, 'listing.updated.v1', 1, $2, 'listing', $3, $4,
                $5, $6, $7, '{}'::jsonb, 'pending', 10, NOW(), NOW(), NOW(), NOW()
            )
            "#,
        )
        .bind(Uuid::now_v7())
        .bind(format!("hermes.{}.listing.updated.v1", self.nats_environment))
        .bind(listing.id)
        .bind(seller_user_id)
        .bind(correlation_id)
        .bind(optional_uuid_from_string(&request_id))
        .bind(outbox_payload)
        .execute(&mut *tx)
        .await
        .map_err(map_asset_error)?;

        tx.commit().await.map_err(map_asset_error)?;
        Ok(Some(listing))
    }

    async fn get_listing_for_seller(
        &self,
        seller_user_id: Uuid,
        listing_id: Uuid,
    ) -> AppAssetResult<Option<ListingSummary>> {
        let row = sqlx::query("SELECT * FROM listings WHERE id = $1 AND seller_id = $2 LIMIT 1")
            .bind(listing_id)
            .bind(seller_user_id)
            .fetch_optional(&self.pool)
            .await
            .map_err(map_asset_error)?;
        row.as_ref().map(row_to_listing_summary).transpose()
    }

    async fn list_listings_for_seller(
        &self,
        filter: ListListingsFilter,
    ) -> AppAssetResult<Vec<ListingSummary>> {
        let rows = sqlx::query(
            r#"
            SELECT *
            FROM listings
            WHERE seller_id = $1
              AND ($2::text IS NULL OR status::text = $2)
            ORDER BY created_at DESC
            LIMIT $3 OFFSET $4
            "#,
        )
        .bind(filter.seller_id)
        .bind(filter.status)
        .bind(filter.page_size.max(1))
        .bind((filter.page.max(1) - 1) * filter.page_size.max(1))
        .fetch_all(&self.pool)
        .await
        .map_err(map_asset_error)?;
        rows.iter().map(row_to_listing_summary).collect()
    }

    async fn list_all_admin_listings(
        &self,
        status: Option<String>,
        page: i64,
        page_size: i64,
    ) -> AppAssetResult<Vec<ListingSummary>> {
        let rows = sqlx::query(
            r#"
            SELECT *
            FROM listings
            WHERE ($1::text IS NULL OR status::text = $1)
            ORDER BY created_at DESC
            LIMIT $2 OFFSET $3
            "#,
        )
        .bind(status)
        .bind(page_size.max(1))
        .bind((page.max(1) - 1) * page_size.max(1))
        .fetch_all(&self.pool)
        .await
        .map_err(map_asset_error)?;
        rows.iter().map(row_to_listing_summary).collect()
    }

    async fn get_listing_admin(&self, listing_id: Uuid) -> AppAssetResult<Option<ListingSummary>> {
        let row = sqlx::query("SELECT * FROM listings WHERE id = $1 LIMIT 1")
            .bind(listing_id)
            .fetch_optional(&self.pool)
            .await
            .map_err(map_asset_error)?;
        row.as_ref().map(row_to_listing_summary).transpose()
    }

    async fn list_listing_events_admin(
        &self,
        listing_id: Uuid,
    ) -> AppAssetResult<Vec<ListingEventSummary>> {
        let rows = sqlx::query(
            "SELECT * FROM listing_events WHERE listing_id = $1 ORDER BY created_at DESC",
        )
        .bind(listing_id)
        .fetch_all(&self.pool)
        .await
        .map_err(map_asset_error)?;
        rows.iter().map(row_to_listing_event_summary).collect()
    }

    async fn publish_listing(
        &self,
        seller_user_id: Uuid,
        listing_id: Uuid,
        visibility: Option<ListingVisibility>,
        reason: Option<String>,
        request_id: Option<String>,
        correlation_id: Option<String>,
    ) -> AppAssetResult<Option<ListingSummary>> {
        let request_id = normalize_optional_non_empty(request_id);
        let correlation_id =
            normalize_optional_non_empty(correlation_id).or_else(|| request_id.clone());
        let reason = normalize_optional_non_empty(reason);
        let mut tx = self.pool.begin().await.map_err(map_asset_error)?;

        let listing_row = sqlx::query("SELECT * FROM listings WHERE id = $1 FOR UPDATE")
            .bind(listing_id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(map_asset_error)?;
        let Some(listing_row) = listing_row else {
            tx.commit().await.map_err(map_asset_error)?;
            return Ok(None);
        };
        let listing_seller_id: Uuid = listing_row
            .try_get("seller_id")
            .map_err(|_| AppAssetError::Internal)?;
        if listing_seller_id != seller_user_id {
            return Err(AppAssetError::Forbidden);
        }
        let from_status: ListingStatus = listing_row
            .try_get("status")
            .map_err(|_| AppAssetError::Internal)?;
        validate_listing_transition(from_status.clone(), ListingStatus::Active)?;
        let asset_id: Uuid = listing_row
            .try_get("asset_id")
            .map_err(|_| AppAssetError::Internal)?;
        let asset_version_id: Uuid = listing_row
            .try_get("asset_version_id")
            .map_err(|_| AppAssetError::Internal)?;

        let asset_row =
            sqlx::query("SELECT status, owner_user_id FROM data_assets WHERE id = $1 FOR UPDATE")
                .bind(asset_id)
                .fetch_one(&mut *tx)
                .await
                .map_err(map_asset_error)?;
        let asset_status: String = asset_row
            .try_get("status")
            .map_err(|_| AppAssetError::Internal)?;
        if asset_status != "approved" {
            return Err(AppAssetError::Unprocessable(
                "asset must be approved".to_string(),
            ));
        }
        let asset_owner_id: Uuid = asset_row
            .try_get("owner_user_id")
            .map_err(|_| AppAssetError::Internal)?;
        if asset_owner_id != seller_user_id {
            return Err(AppAssetError::Forbidden);
        }

        let version_status: Option<String> = sqlx::query_scalar(
            "SELECT status FROM data_asset_versions WHERE id = $1 AND asset_id = $2 LIMIT 1",
        )
        .bind(asset_version_id)
        .bind(asset_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(map_asset_error)?;
        if version_status.as_deref() != Some("approved") {
            return Err(AppAssetError::Unprocessable(
                "asset version must be approved".to_string(),
            ));
        }

        let active_sales_plan_count: i64 = sqlx::query_scalar(
            "SELECT COUNT(1)::bigint FROM sales_plans WHERE listing_id = $1 AND status = 'active'",
        )
        .bind(listing_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(map_asset_error)?;
        if active_sales_plan_count <= 0 {
            return Err(AppAssetError::Unprocessable(
                "listing requires at least one active sales plan".to_string(),
            ));
        }

        let duplicate_active: bool = sqlx::query_scalar(
            r#"
            SELECT EXISTS(
                SELECT 1
                FROM listings
                WHERE asset_version_id = $1
                  AND status = 'active'
                  AND id <> $2
            )
            "#,
        )
        .bind(asset_version_id)
        .bind(listing_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(map_asset_error)?;
        if duplicate_active {
            return Err(AppAssetError::Conflict(
                "active listing already exists for this asset version".to_string(),
            ));
        }

        let to_visibility = visibility.unwrap_or_else(|| {
            listing_row
                .try_get::<ListingVisibility, _>("visibility")
                .unwrap_or(ListingVisibility::Private)
        });
        let updated = sqlx::query(
            r#"
            UPDATE listings
            SET status = 'active',
                visibility = $2::listing_visibility,
                published_at = NOW(),
                paused_at = NULL,
                updated_by = $3,
                updated_at = NOW(),
                version = version + 1
            WHERE id = $1
            RETURNING *
            "#,
        )
        .bind(listing_id)
        .bind(listing_visibility_as_str(&to_visibility.clone()))
        .bind(seller_user_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(map_asset_error)?;
        let listing = row_to_listing_summary(&updated)?;

        let event_hash = format!(
            "{:x}",
            Sha256::digest(
                format!(
                    "{listing_id}:{seller_user_id}:listing.published:{:?}",
                    request_id
                )
                .as_bytes()
            )
        );
        sqlx::query(
            r#"
            INSERT INTO listing_events (
                id, listing_id, sales_plan_id, actor_id, actor_role, action, from_status, to_status,
                comment, metadata, event_hash, request_id, correlation_id, created_at
            ) VALUES (
                $1, $2, NULL, $3, 'seller', 'listing.published', $4, 'active',
                $5, '{}'::jsonb, $6, $7, $8, NOW()
            )
            "#,
        )
        .bind(Uuid::now_v7())
        .bind(listing_id)
        .bind(seller_user_id)
        .bind(listing_status_as_str(&from_status))
        .bind(reason.clone())
        .bind(event_hash.clone())
        .bind(optional_uuid_from_string(&request_id))
        .bind(optional_uuid_from_string(&correlation_id))
        .execute(&mut *tx)
        .await
        .map_err(map_asset_error)?;

        let audit_payload = serde_json::json!({
            "listing_id": listing.id,
            "sales_plan_id": serde_json::Value::Null,
            "sales_plan_version_id": serde_json::Value::Null,
            "asset_id": listing.asset_id,
            "asset_version_id": listing.asset_version_id,
            "from_status": listing_status_as_str(&from_status),
            "to_status": "active",
            "price_amount": serde_json::Value::Null,
            "currency": serde_json::Value::Null,
            "billing_model": serde_json::Value::Null,
            "license_scope": serde_json::Value::Null,
            "delivery_mode": serde_json::Value::Null,
            "request_id": request_id,
            "correlation_id": correlation_id,
        });
        sqlx::query(
            r#"
            INSERT INTO audit_logs (
                id, actor_user_id, actor_role, action, resource_type, resource_id,
                request_id, correlation_id, payload, event_hash, created_at
            ) VALUES (
                $1, $2, 'seller', 'listing.published', 'listing', $3,
                $4, $5, $6, $7, NOW()
            )
            "#,
        )
        .bind(Uuid::now_v7())
        .bind(seller_user_id)
        .bind(listing_id)
        .bind(request_id.clone())
        .bind(correlation_id.clone())
        .bind(audit_payload)
        .bind(format!(
            "{:x}",
            Sha256::digest(
                format!(
                    "{listing_id}:{seller_user_id}:listing.published.audit:{:?}",
                    request_id
                )
                .as_bytes()
            )
        ))
        .execute(&mut *tx)
        .await
        .map_err(map_asset_error)?;

        let outbox_payload = serde_json::json!({
            "event_id": Uuid::now_v7(),
            "event_type": "listing.published.v1",
            "schema_version": 1,
            "aggregate_type": "listing",
            "aggregate_id": listing.id,
            "actor_id": seller_user_id,
            "correlation_id": correlation_id,
            "causation_id": request_id,
            "occurred_at": OffsetDateTime::now_utc(),
            "payload": {
                "listing_id": listing.id,
                "seller_id": listing.seller_id,
                "asset_id": listing.asset_id,
                "asset_version_id": listing.asset_version_id,
                "status": "active",
                "visibility": listing_visibility_as_str(&listing.visibility.clone()),
            }
        });
        sqlx::query(
            r#"
            INSERT INTO outbox_events (
                id, event_type, event_version, subject, aggregate_type, aggregate_id, actor_user_id,
                correlation_id, causation_id, payload, metadata, status, max_attempts, next_attempt_at, occurred_at, created_at, updated_at
            ) VALUES (
                $1, 'listing.published.v1', 1, $2, 'listing', $3, $4,
                $5, $6, $7, '{}'::jsonb, 'pending', 10, NOW(), NOW(), NOW(), NOW()
            )
            "#,
        )
        .bind(Uuid::now_v7())
        .bind(format!("hermes.{}.listing.published.v1", self.nats_environment))
        .bind(listing.id)
        .bind(seller_user_id)
        .bind(correlation_id)
        .bind(optional_uuid_from_string(&request_id))
        .bind(outbox_payload)
        .execute(&mut *tx)
        .await
        .map_err(map_asset_error)?;

        tx.commit().await.map_err(map_asset_error)?;
        Ok(Some(listing))
    }

    async fn pause_listing(
        &self,
        seller_user_id: Uuid,
        listing_id: Uuid,
        reason: Option<String>,
        request_id: Option<String>,
        correlation_id: Option<String>,
    ) -> AppAssetResult<Option<ListingSummary>> {
        let request_id = normalize_optional_non_empty(request_id);
        let correlation_id =
            normalize_optional_non_empty(correlation_id).or_else(|| request_id.clone());
        let reason = normalize_optional_non_empty(reason);
        let mut tx = self.pool.begin().await.map_err(map_asset_error)?;

        let current = sqlx::query("SELECT * FROM listings WHERE id=$1 FOR UPDATE")
            .bind(listing_id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(map_asset_error)?;
        let Some(current) = current else {
            tx.commit().await.map_err(map_asset_error)?;
            return Ok(None);
        };
        let seller_id: Uuid = current
            .try_get("seller_id")
            .map_err(|_| AppAssetError::Internal)?;
        if seller_id != seller_user_id {
            return Err(AppAssetError::Forbidden);
        }
        let from_status: ListingStatus = current
            .try_get("status")
            .map_err(|_| AppAssetError::Internal)?;
        validate_listing_transition(from_status.clone(), ListingStatus::Paused)?;
        let updated = sqlx::query(
            r#"
            UPDATE listings
            SET status='paused',
                paused_at=NOW(),
                updated_by=$2,
                updated_at=NOW(),
                version=version+1
            WHERE id=$1
            RETURNING *
            "#,
        )
        .bind(listing_id)
        .bind(seller_user_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(map_asset_error)?;
        let listing = row_to_listing_summary(&updated)?;

        let event_hash = format!(
            "{:x}",
            Sha256::digest(
                format!(
                    "{listing_id}:{seller_user_id}:listing.paused:{:?}",
                    request_id
                )
                .as_bytes()
            )
        );
        sqlx::query(
            r#"
            INSERT INTO listing_events (
                id, listing_id, sales_plan_id, actor_id, actor_role, action, from_status, to_status,
                comment, metadata, event_hash, request_id, correlation_id, created_at
            ) VALUES (
                $1, $2, NULL, $3, 'seller', 'listing.paused', $4, 'paused',
                $5, '{}'::jsonb, $6, $7, $8, NOW()
            )
            "#,
        )
        .bind(Uuid::now_v7())
        .bind(listing_id)
        .bind(seller_user_id)
        .bind(listing_status_as_str(&from_status))
        .bind(reason)
        .bind(event_hash.clone())
        .bind(optional_uuid_from_string(&request_id))
        .bind(optional_uuid_from_string(&correlation_id))
        .execute(&mut *tx)
        .await
        .map_err(map_asset_error)?;

        let audit_payload = serde_json::json!({
            "listing_id": listing.id,
            "sales_plan_id": serde_json::Value::Null,
            "sales_plan_version_id": serde_json::Value::Null,
            "asset_id": listing.asset_id,
            "asset_version_id": listing.asset_version_id,
            "from_status": listing_status_as_str(&from_status),
            "to_status": "paused",
            "price_amount": serde_json::Value::Null,
            "currency": serde_json::Value::Null,
            "billing_model": serde_json::Value::Null,
            "license_scope": serde_json::Value::Null,
            "delivery_mode": serde_json::Value::Null,
            "request_id": request_id,
            "correlation_id": correlation_id,
        });
        sqlx::query(
            r#"
            INSERT INTO audit_logs (
                id, actor_user_id, actor_role, action, resource_type, resource_id,
                request_id, correlation_id, payload, event_hash, created_at
            ) VALUES (
                $1, $2, 'seller', 'listing.paused', 'listing', $3,
                $4, $5, $6, $7, NOW()
            )
            "#,
        )
        .bind(Uuid::now_v7())
        .bind(seller_user_id)
        .bind(listing.id)
        .bind(request_id.clone())
        .bind(correlation_id.clone())
        .bind(audit_payload)
        .bind(format!(
            "{:x}",
            Sha256::digest(
                format!(
                    "{listing_id}:{seller_user_id}:listing.paused.audit:{:?}",
                    request_id
                )
                .as_bytes()
            )
        ))
        .execute(&mut *tx)
        .await
        .map_err(map_asset_error)?;

        let outbox_payload = serde_json::json!({
            "event_id": Uuid::now_v7(),
            "event_type": "listing.paused.v1",
            "schema_version": 1,
            "aggregate_type": "listing",
            "aggregate_id": listing.id,
            "actor_id": seller_user_id,
            "correlation_id": correlation_id,
            "causation_id": request_id,
            "occurred_at": OffsetDateTime::now_utc(),
            "payload": {
                "listing_id": listing.id,
                "seller_id": listing.seller_id,
                "asset_id": listing.asset_id,
                "asset_version_id": listing.asset_version_id,
                "status": "paused",
                "visibility": listing_visibility_as_str(&listing.visibility.clone()),
            }
        });
        sqlx::query(
            r#"
            INSERT INTO outbox_events (
                id, event_type, event_version, subject, aggregate_type, aggregate_id, actor_user_id,
                correlation_id, causation_id, payload, metadata, status, max_attempts, next_attempt_at, occurred_at, created_at, updated_at
            ) VALUES (
                $1, 'listing.paused.v1', 1, $2, 'listing', $3, $4,
                $5, $6, $7, '{}'::jsonb, 'pending', 10, NOW(), NOW(), NOW(), NOW()
            )
            "#,
        )
        .bind(Uuid::now_v7())
        .bind(format!("hermes.{}.listing.paused.v1", self.nats_environment))
        .bind(listing.id)
        .bind(seller_user_id)
        .bind(correlation_id)
        .bind(optional_uuid_from_string(&request_id))
        .bind(outbox_payload)
        .execute(&mut *tx)
        .await
        .map_err(map_asset_error)?;

        tx.commit().await.map_err(map_asset_error)?;
        Ok(Some(listing))
    }

    async fn archive_listing(
        &self,
        seller_user_id: Uuid,
        listing_id: Uuid,
        reason: Option<String>,
        request_id: Option<String>,
        correlation_id: Option<String>,
    ) -> AppAssetResult<Option<ListingSummary>> {
        let request_id = normalize_optional_non_empty(request_id);
        let correlation_id =
            normalize_optional_non_empty(correlation_id).or_else(|| request_id.clone());
        let reason = normalize_optional_non_empty(reason);
        let mut tx = self.pool.begin().await.map_err(map_asset_error)?;

        let current = sqlx::query("SELECT * FROM listings WHERE id=$1 FOR UPDATE")
            .bind(listing_id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(map_asset_error)?;
        let Some(current) = current else {
            tx.commit().await.map_err(map_asset_error)?;
            return Ok(None);
        };
        let seller_id: Uuid = current
            .try_get("seller_id")
            .map_err(|_| AppAssetError::Internal)?;
        if seller_id != seller_user_id {
            return Err(AppAssetError::Forbidden);
        }
        let from_status: ListingStatus = current
            .try_get("status")
            .map_err(|_| AppAssetError::Internal)?;
        validate_listing_transition(from_status.clone(), ListingStatus::Archived)?;

        let updated = sqlx::query(
            r#"
            UPDATE listings
            SET status='archived',
                archived_at=NOW(),
                updated_by=$2,
                updated_at=NOW(),
                version=version+1
            WHERE id=$1
            RETURNING *
            "#,
        )
        .bind(listing_id)
        .bind(seller_user_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(map_asset_error)?;
        let listing = row_to_listing_summary(&updated)?;

        let event_hash = format!(
            "{:x}",
            Sha256::digest(
                format!(
                    "{listing_id}:{seller_user_id}:listing.archived:{:?}",
                    request_id
                )
                .as_bytes()
            )
        );
        sqlx::query(
            r#"
            INSERT INTO listing_events (
                id, listing_id, sales_plan_id, actor_id, actor_role, action, from_status, to_status,
                comment, metadata, event_hash, request_id, correlation_id, created_at
            ) VALUES (
                $1, $2, NULL, $3, 'seller', 'listing.archived', $4, 'archived',
                $5, '{}'::jsonb, $6, $7, $8, NOW()
            )
            "#,
        )
        .bind(Uuid::now_v7())
        .bind(listing.id)
        .bind(seller_user_id)
        .bind(listing_status_as_str(&from_status))
        .bind(reason)
        .bind(event_hash.clone())
        .bind(optional_uuid_from_string(&request_id))
        .bind(optional_uuid_from_string(&correlation_id))
        .execute(&mut *tx)
        .await
        .map_err(map_asset_error)?;

        let audit_payload = serde_json::json!({
            "listing_id": listing.id,
            "sales_plan_id": serde_json::Value::Null,
            "sales_plan_version_id": serde_json::Value::Null,
            "asset_id": listing.asset_id,
            "asset_version_id": listing.asset_version_id,
            "from_status": listing_status_as_str(&from_status),
            "to_status": "archived",
            "price_amount": serde_json::Value::Null,
            "currency": serde_json::Value::Null,
            "billing_model": serde_json::Value::Null,
            "license_scope": serde_json::Value::Null,
            "delivery_mode": serde_json::Value::Null,
            "request_id": request_id,
            "correlation_id": correlation_id,
        });
        sqlx::query(
            r#"
            INSERT INTO audit_logs (
                id, actor_user_id, actor_role, action, resource_type, resource_id,
                request_id, correlation_id, payload, event_hash, created_at
            ) VALUES (
                $1, $2, 'seller', 'listing.archived', 'listing', $3,
                $4, $5, $6, $7, NOW()
            )
            "#,
        )
        .bind(Uuid::now_v7())
        .bind(seller_user_id)
        .bind(listing.id)
        .bind(request_id.clone())
        .bind(correlation_id.clone())
        .bind(audit_payload)
        .bind(format!(
            "{:x}",
            Sha256::digest(
                format!(
                    "{listing_id}:{seller_user_id}:listing.archived.audit:{:?}",
                    request_id
                )
                .as_bytes()
            )
        ))
        .execute(&mut *tx)
        .await
        .map_err(map_asset_error)?;

        let outbox_payload = serde_json::json!({
            "event_id": Uuid::now_v7(),
            "event_type": "listing.archived.v1",
            "schema_version": 1,
            "aggregate_type": "listing",
            "aggregate_id": listing.id,
            "actor_id": seller_user_id,
            "correlation_id": correlation_id,
            "causation_id": request_id,
            "occurred_at": OffsetDateTime::now_utc(),
            "payload": {
                "listing_id": listing.id,
                "seller_id": listing.seller_id,
                "asset_id": listing.asset_id,
                "asset_version_id": listing.asset_version_id,
                "status": "archived",
                "visibility": listing_visibility_as_str(&listing.visibility.clone()),
            }
        });
        sqlx::query(
            r#"
            INSERT INTO outbox_events (
                id, event_type, event_version, subject, aggregate_type, aggregate_id, actor_user_id,
                correlation_id, causation_id, payload, metadata, status, max_attempts, next_attempt_at, occurred_at, created_at, updated_at
            ) VALUES (
                $1, 'listing.archived.v1', 1, $2, 'listing', $3, $4,
                $5, $6, $7, '{}'::jsonb, 'pending', 10, NOW(), NOW(), NOW(), NOW()
            )
            "#,
        )
        .bind(Uuid::now_v7())
        .bind(format!("hermes.{}.listing.archived.v1", self.nats_environment))
        .bind(listing.id)
        .bind(seller_user_id)
        .bind(correlation_id)
        .bind(optional_uuid_from_string(&request_id))
        .bind(outbox_payload)
        .execute(&mut *tx)
        .await
        .map_err(map_asset_error)?;

        tx.commit().await.map_err(map_asset_error)?;
        Ok(Some(listing))
    }

    async fn force_unlist_listing(
        &self,
        admin_user_id: Uuid,
        listing_id: Uuid,
        reason: String,
        request_id: Option<String>,
        correlation_id: Option<String>,
    ) -> AppAssetResult<Option<ListingSummary>> {
        let request_id = normalize_optional_non_empty(request_id);
        let correlation_id =
            normalize_optional_non_empty(correlation_id).or_else(|| request_id.clone());
        let reason = reason.trim().to_string();
        let mut tx = self.pool.begin().await.map_err(map_asset_error)?;
        let current = sqlx::query("SELECT * FROM listings WHERE id=$1 FOR UPDATE")
            .bind(listing_id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(map_asset_error)?;
        let Some(current) = current else {
            tx.commit().await.map_err(map_asset_error)?;
            return Ok(None);
        };
        let from_status: ListingStatus = current
            .try_get("status")
            .map_err(|_| AppAssetError::Internal)?;
        validate_listing_transition(from_status.clone(), ListingStatus::ForceUnlisted)?;
        let updated = sqlx::query(
            r#"
            UPDATE listings
            SET status='force_unlisted',
                force_unlisted_at=NOW(),
                force_unlisted_by=$2,
                force_unlisted_reason=$3,
                updated_by=$2,
                updated_at=NOW(),
                version=version+1
            WHERE id=$1
            RETURNING *
            "#,
        )
        .bind(listing_id)
        .bind(admin_user_id)
        .bind(reason.clone())
        .fetch_one(&mut *tx)
        .await
        .map_err(map_asset_error)?;
        let listing = row_to_listing_summary(&updated)?;

        sqlx::query(
            r#"
            UPDATE sales_plans
            SET status='paused',
                paused_at=NOW(),
                updated_by=$2,
                updated_at=NOW(),
                version=version+1
            WHERE listing_id=$1
              AND status='active'
            "#,
        )
        .bind(listing_id)
        .bind(admin_user_id)
        .execute(&mut *tx)
        .await
        .map_err(map_asset_error)?;

        let event_hash = format!(
            "{:x}",
            Sha256::digest(
                format!(
                    "{listing_id}:{admin_user_id}:listing.force_unlisted:{:?}",
                    request_id
                )
                .as_bytes()
            )
        );
        sqlx::query(
            r#"
            INSERT INTO listing_events (
                id, listing_id, sales_plan_id, actor_id, actor_role, action, from_status, to_status,
                comment, metadata, event_hash, request_id, correlation_id, created_at
            ) VALUES (
                $1, $2, NULL, $3, 'admin', 'listing.force_unlisted', $4, 'force_unlisted',
                $5, '{}'::jsonb, $6, $7, $8, NOW()
            )
            "#,
        )
        .bind(Uuid::now_v7())
        .bind(listing.id)
        .bind(admin_user_id)
        .bind(listing_status_as_str(&from_status))
        .bind(reason.clone())
        .bind(event_hash.clone())
        .bind(optional_uuid_from_string(&request_id))
        .bind(optional_uuid_from_string(&correlation_id))
        .execute(&mut *tx)
        .await
        .map_err(map_asset_error)?;

        let audit_payload = serde_json::json!({
            "listing_id": listing.id,
            "sales_plan_id": serde_json::Value::Null,
            "sales_plan_version_id": serde_json::Value::Null,
            "asset_id": listing.asset_id,
            "asset_version_id": listing.asset_version_id,
            "from_status": listing_status_as_str(&from_status),
            "to_status": "force_unlisted",
            "price_amount": serde_json::Value::Null,
            "currency": serde_json::Value::Null,
            "billing_model": serde_json::Value::Null,
            "license_scope": serde_json::Value::Null,
            "delivery_mode": serde_json::Value::Null,
            "request_id": request_id,
            "correlation_id": correlation_id,
        });
        sqlx::query(
            r#"
            INSERT INTO audit_logs (
                id, actor_user_id, actor_role, action, resource_type, resource_id,
                request_id, correlation_id, payload, event_hash, created_at
            ) VALUES (
                $1, $2, 'admin', 'listing.force_unlisted', 'listing', $3,
                $4, $5, $6, $7, NOW()
            )
            "#,
        )
        .bind(Uuid::now_v7())
        .bind(admin_user_id)
        .bind(listing.id)
        .bind(request_id.clone())
        .bind(correlation_id.clone())
        .bind(audit_payload)
        .bind(format!(
            "{:x}",
            Sha256::digest(
                format!(
                    "{listing_id}:{admin_user_id}:listing.force_unlisted.audit:{:?}",
                    request_id
                )
                .as_bytes()
            )
        ))
        .execute(&mut *tx)
        .await
        .map_err(map_asset_error)?;

        let outbox_payload = serde_json::json!({
            "event_id": Uuid::now_v7(),
            "event_type": "listing.force_unlisted.v1",
            "schema_version": 1,
            "aggregate_type": "listing",
            "aggregate_id": listing.id,
            "actor_id": admin_user_id,
            "correlation_id": correlation_id,
            "causation_id": request_id,
            "occurred_at": OffsetDateTime::now_utc(),
            "payload": {
                "listing_id": listing.id,
                "seller_id": listing.seller_id,
                "asset_id": listing.asset_id,
                "asset_version_id": listing.asset_version_id,
                "status": "force_unlisted",
                "visibility": listing_visibility_as_str(&listing.visibility.clone()),
            }
        });
        sqlx::query(
            r#"
            INSERT INTO outbox_events (
                id, event_type, event_version, subject, aggregate_type, aggregate_id, actor_user_id,
                correlation_id, causation_id, payload, metadata, status, max_attempts, next_attempt_at, occurred_at, created_at, updated_at
            ) VALUES (
                $1, 'listing.force_unlisted.v1', 1, $2, 'listing', $3, $4,
                $5, $6, $7, '{}'::jsonb, 'pending', 10, NOW(), NOW(), NOW(), NOW()
            )
            "#,
        )
        .bind(Uuid::now_v7())
        .bind(format!(
            "hermes.{}.listing.force_unlisted.v1",
            self.nats_environment
        ))
        .bind(listing.id)
        .bind(admin_user_id)
        .bind(correlation_id)
        .bind(optional_uuid_from_string(&request_id))
        .bind(outbox_payload)
        .execute(&mut *tx)
        .await
        .map_err(map_asset_error)?;

        tx.commit().await.map_err(map_asset_error)?;
        Ok(Some(listing))
    }

    async fn restore_listing(
        &self,
        admin_user_id: Uuid,
        listing_id: Uuid,
        req: RestoreListingRequest,
        request_id: Option<String>,
        correlation_id: Option<String>,
    ) -> AppAssetResult<Option<ListingSummary>> {
        let request_id = normalize_optional_non_empty(request_id);
        let correlation_id =
            normalize_optional_non_empty(correlation_id).or_else(|| request_id.clone());
        let reason = normalize_optional_non_empty(req.reason);
        let mut tx = self.pool.begin().await.map_err(map_asset_error)?;

        let current = sqlx::query("SELECT * FROM listings WHERE id=$1 FOR UPDATE")
            .bind(listing_id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(map_asset_error)?;
        let Some(current) = current else {
            tx.commit().await.map_err(map_asset_error)?;
            return Ok(None);
        };
        let from_status: ListingStatus = current
            .try_get("status")
            .map_err(|_| AppAssetError::Internal)?;
        if from_status != ListingStatus::ForceUnlisted {
            return Err(AppAssetError::Unprocessable(
                "only force_unlisted listing can be restored".to_string(),
            ));
        }
        let updated = sqlx::query(
            r#"
            UPDATE listings
            SET status='paused',
                paused_at=NOW(),
                updated_by=$2,
                updated_at=NOW(),
                version=version+1
            WHERE id=$1
            RETURNING *
            "#,
        )
        .bind(listing_id)
        .bind(admin_user_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(map_asset_error)?;
        let listing = row_to_listing_summary(&updated)?;

        let event_hash = format!(
            "{:x}",
            Sha256::digest(
                format!(
                    "{listing_id}:{admin_user_id}:listing.restored:{:?}",
                    request_id
                )
                .as_bytes()
            )
        );
        sqlx::query(
            r#"
            INSERT INTO listing_events (
                id, listing_id, sales_plan_id, actor_id, actor_role, action, from_status, to_status,
                comment, metadata, event_hash, request_id, correlation_id, created_at
            ) VALUES (
                $1, $2, NULL, $3, 'admin', 'listing.restored', 'force_unlisted', 'paused',
                $4, '{}'::jsonb, $5, $6, $7, NOW()
            )
            "#,
        )
        .bind(Uuid::now_v7())
        .bind(listing.id)
        .bind(admin_user_id)
        .bind(reason)
        .bind(event_hash.clone())
        .bind(optional_uuid_from_string(&request_id))
        .bind(optional_uuid_from_string(&correlation_id))
        .execute(&mut *tx)
        .await
        .map_err(map_asset_error)?;

        let audit_payload = serde_json::json!({
            "listing_id": listing.id,
            "sales_plan_id": serde_json::Value::Null,
            "sales_plan_version_id": serde_json::Value::Null,
            "asset_id": listing.asset_id,
            "asset_version_id": listing.asset_version_id,
            "from_status": "force_unlisted",
            "to_status": "paused",
            "price_amount": serde_json::Value::Null,
            "currency": serde_json::Value::Null,
            "billing_model": serde_json::Value::Null,
            "license_scope": serde_json::Value::Null,
            "delivery_mode": serde_json::Value::Null,
            "request_id": request_id,
            "correlation_id": correlation_id,
        });
        sqlx::query(
            r#"
            INSERT INTO audit_logs (
                id, actor_user_id, actor_role, action, resource_type, resource_id,
                request_id, correlation_id, payload, event_hash, created_at
            ) VALUES (
                $1, $2, 'admin', 'listing.restored', 'listing', $3,
                $4, $5, $6, $7, NOW()
            )
            "#,
        )
        .bind(Uuid::now_v7())
        .bind(admin_user_id)
        .bind(listing.id)
        .bind(request_id.clone())
        .bind(correlation_id.clone())
        .bind(audit_payload)
        .bind(format!(
            "{:x}",
            Sha256::digest(
                format!(
                    "{listing_id}:{admin_user_id}:listing.restored.audit:{:?}",
                    request_id
                )
                .as_bytes()
            )
        ))
        .execute(&mut *tx)
        .await
        .map_err(map_asset_error)?;

        let outbox_payload = serde_json::json!({
            "event_id": Uuid::now_v7(),
            "event_type": "listing.restored.v1",
            "schema_version": 1,
            "aggregate_type": "listing",
            "aggregate_id": listing.id,
            "actor_id": admin_user_id,
            "correlation_id": correlation_id,
            "causation_id": request_id,
            "occurred_at": OffsetDateTime::now_utc(),
            "payload": {
                "listing_id": listing.id,
                "seller_id": listing.seller_id,
                "asset_id": listing.asset_id,
                "asset_version_id": listing.asset_version_id,
                "status": "paused",
                "visibility": listing_visibility_as_str(&listing.visibility.clone()),
            }
        });
        sqlx::query(
            r#"
            INSERT INTO outbox_events (
                id, event_type, event_version, subject, aggregate_type, aggregate_id, actor_user_id,
                correlation_id, causation_id, payload, metadata, status, max_attempts, next_attempt_at, occurred_at, created_at, updated_at
            ) VALUES (
                $1, 'listing.restored.v1', 1, $2, 'listing', $3, $4,
                $5, $6, $7, '{}'::jsonb, 'pending', 10, NOW(), NOW(), NOW(), NOW()
            )
            "#,
        )
        .bind(Uuid::now_v7())
        .bind(format!("hermes.{}.listing.restored.v1", self.nats_environment))
        .bind(listing.id)
        .bind(admin_user_id)
        .bind(correlation_id)
        .bind(optional_uuid_from_string(&request_id))
        .bind(outbox_payload)
        .execute(&mut *tx)
        .await
        .map_err(map_asset_error)?;

        tx.commit().await.map_err(map_asset_error)?;
        Ok(Some(listing))
    }

    async fn create_sales_plan(
        &self,
        seller_user_id: Uuid,
        listing_id: Uuid,
        req: CreateSalesPlanRequest,
        idempotency_key: Option<String>,
        request_id: Option<String>,
        correlation_id: Option<String>,
    ) -> AppAssetResult<SalesPlanSummary> {
        let request_id = normalize_optional_non_empty(request_id);
        let correlation_id =
            normalize_optional_non_empty(correlation_id).or_else(|| request_id.clone());
        let idempotency_key = normalize_optional_non_empty(idempotency_key);
        if let Some(ref idem) = idempotency_key
            && let Some(row) = sqlx::query(
                r#"
                SELECT sp.*, spv.id AS active_version_id
                FROM sales_plans sp
                LEFT JOIN sales_plan_versions spv
                  ON spv.sales_plan_id = sp.id
                 AND spv.version_no = sp.active_version_no
                WHERE sp.seller_id = $1 AND sp.listing_id = $2 AND sp.idempotency_key = $3
                LIMIT 1
                "#,
            )
            .bind(seller_user_id)
            .bind(listing_id)
            .bind(idem)
            .fetch_optional(&self.pool)
            .await
            .map_err(map_asset_error)?
        {
            return row_to_sales_plan_summary(&row);
        }

        if req.valid_days.is_some_and(|x| x <= 0)
            || req.download_limit.is_some_and(|x| x < 0)
            || req.api_call_limit.is_some_and(|x| x < 0)
            || req.api_rate_limit_per_minute.is_some_and(|x| x < 0)
        {
            return Err(AppAssetError::InvalidInput(
                "invalid sales plan limits".to_string(),
            ));
        }
        if req.currency.len() != 3 || req.currency != req.currency.to_ascii_uppercase() {
            return Err(AppAssetError::InvalidInput(
                "currency must be uppercase 3-char code".to_string(),
            ));
        }
        let price_amount = parse_price_amount_decimal(&req.price_amount)?;

        let mut tx = self.pool.begin().await.map_err(map_asset_error)?;
        let listing_row = sqlx::query("SELECT * FROM listings WHERE id = $1 FOR UPDATE")
            .bind(listing_id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(map_asset_error)?
            .ok_or(AppAssetError::NotFound)?;
        let listing_seller_id: Uuid = listing_row
            .try_get("seller_id")
            .map_err(|_| AppAssetError::Internal)?;
        if listing_seller_id != seller_user_id {
            return Err(AppAssetError::Forbidden);
        }
        let listing_status: ListingStatus = listing_row
            .try_get("status")
            .map_err(|_| AppAssetError::Internal)?;
        if matches!(
            listing_status,
            ListingStatus::Archived | ListingStatus::ForceUnlisted
        ) {
            return Err(AppAssetError::Unprocessable(
                "listing does not allow sales plan changes".to_string(),
            ));
        }

        let asset_id: Uuid = listing_row
            .try_get("asset_id")
            .map_err(|_| AppAssetError::Internal)?;
        let asset_version_id: Uuid = listing_row
            .try_get("asset_version_id")
            .map_err(|_| AppAssetError::Internal)?;
        let req_currency = req.currency.clone();
        let req_terms = req.terms.clone();
        let req_billing_model = req.billing_model.clone();
        let req_license_scope = req.license_scope.clone();
        let req_delivery_mode = req.delivery_mode.clone();
        let sales_plan_id = Uuid::now_v7();
        let plan_row = sqlx::query(
            r#"
            INSERT INTO sales_plans (
                id, listing_id, seller_id, asset_id, asset_version_id, name, description,
                status, billing_model, license_scope, delivery_mode, currency, price_amount,
                valid_days, download_limit, api_call_limit, api_rate_limit_per_minute,
                min_purchase_quantity, max_purchase_quantity, terms, active_version_no, idempotency_key,
                created_by, created_at, updated_at
            ) VALUES (
                $1, $2, $3, $4, $5, $6, $7,
                'draft', $8::billing_model, $9::license_scope, $10::delivery_mode, $11, $12,
                $13, $14, $15, $16,
                $17, $18, $19, 1, $20,
                $21, NOW(), NOW()
            )
            RETURNING *
            "#,
        )
        .bind(sales_plan_id)
        .bind(listing_id)
        .bind(seller_user_id)
        .bind(asset_id)
        .bind(asset_version_id)
        .bind(req.name.trim())
        .bind(req.description.as_deref().map(str::trim))
        .bind(billing_model_as_str(&req_billing_model))
        .bind(license_scope_as_str(&req_license_scope))
        .bind(delivery_mode_as_str(&req_delivery_mode))
        .bind(req_currency.clone())
        .bind(price_amount)
        .bind(req.valid_days)
        .bind(req.download_limit)
        .bind(req.api_call_limit)
        .bind(req.api_rate_limit_per_minute)
        .bind(req.min_purchase_quantity.unwrap_or(1).max(1))
        .bind(req.max_purchase_quantity)
        .bind(req_terms.clone())
        .bind(idempotency_key)
        .bind(seller_user_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(map_asset_error)?;

        let snapshot = serde_json::json!({
            "sales_plan_id": sales_plan_id,
            "listing_id": listing_id,
            "asset_id": asset_id,
            "asset_version_id": asset_version_id,
            "name": req.name.trim(),
            "billing_model": billing_model_as_str(&req_billing_model),
            "license_scope": license_scope_as_str(&req_license_scope),
            "delivery_mode": delivery_mode_as_str(&req_delivery_mode),
            "currency": req_currency.clone(),
            "price_amount": decimal_to_price_string(price_amount),
            "valid_days": req.valid_days,
            "download_limit": req.download_limit,
            "api_call_limit": req.api_call_limit,
            "api_rate_limit_per_minute": req.api_rate_limit_per_minute,
            "terms": req_terms.clone(),
        });
        let snapshot_hash = format!("{:x}", Sha256::digest(snapshot.to_string().as_bytes()));
        let sales_plan_version_id = Uuid::now_v7();
        sqlx::query(
            r#"
            INSERT INTO sales_plan_versions (
                id, sales_plan_id, version_no, listing_id, asset_id, asset_version_id,
                name, description, billing_model, license_scope, delivery_mode, currency, price_amount,
                valid_days, download_limit, api_call_limit, api_rate_limit_per_minute, terms, snapshot_hash, created_by, created_at
            ) VALUES (
                $1, $2, 1, $3, $4, $5,
                $6, $7, $8::billing_model, $9::license_scope, $10::delivery_mode, $11, $12,
                $13, $14, $15, $16, $17, $18, $19, NOW()
            )
            "#,
        )
        .bind(sales_plan_version_id)
        .bind(sales_plan_id)
        .bind(listing_id)
        .bind(asset_id)
        .bind(asset_version_id)
        .bind(req.name.trim())
        .bind(req.description.as_deref().map(str::trim))
        .bind(billing_model_as_str(&req_billing_model))
        .bind(license_scope_as_str(&req_license_scope))
        .bind(delivery_mode_as_str(&req_delivery_mode))
        .bind(req_currency)
        .bind(price_amount)
        .bind(req.valid_days)
        .bind(req.download_limit)
        .bind(req.api_call_limit)
        .bind(req.api_rate_limit_per_minute)
        .bind(req_terms)
        .bind(snapshot_hash)
        .bind(seller_user_id)
        .execute(&mut *tx)
        .await
        .map_err(map_asset_error)?;

        let event_hash = format!(
            "{:x}",
            Sha256::digest(
                format!(
                    "{sales_plan_id}:{seller_user_id}:sales_plan.created:{:?}",
                    request_id
                )
                .as_bytes()
            )
        );
        sqlx::query(
            r#"
            INSERT INTO listing_events (
                id, listing_id, sales_plan_id, actor_id, actor_role, action, from_status, to_status,
                comment, metadata, event_hash, request_id, correlation_id, created_at
            ) VALUES (
                $1, $2, $3, $4, 'seller', 'sales_plan.created', NULL, 'draft',
                NULL, '{}'::jsonb, $5, $6, $7, NOW()
            )
            "#,
        )
        .bind(Uuid::now_v7())
        .bind(listing_id)
        .bind(sales_plan_id)
        .bind(seller_user_id)
        .bind(event_hash.clone())
        .bind(optional_uuid_from_string(&request_id))
        .bind(optional_uuid_from_string(&correlation_id))
        .execute(&mut *tx)
        .await
        .map_err(map_asset_error)?;

        let audit_payload = serde_json::json!({
            "listing_id": listing_id,
            "sales_plan_id": sales_plan_id,
            "sales_plan_version_id": sales_plan_version_id,
            "asset_id": asset_id,
            "asset_version_id": asset_version_id,
            "from_status": serde_json::Value::Null,
            "to_status": "draft",
            "price_amount": decimal_to_price_string(price_amount),
            "currency": plan_row.try_get::<String, _>("currency").unwrap_or_else(|_| "CNY".to_string()),
            "billing_model": plan_row.try_get::<String, _>("billing_model").unwrap_or_else(|_| "one_time".to_string()),
            "license_scope": plan_row.try_get::<String, _>("license_scope").unwrap_or_else(|_| "download_once".to_string()),
            "delivery_mode": plan_row.try_get::<String, _>("delivery_mode").unwrap_or_else(|_| "download".to_string()),
            "request_id": request_id,
            "correlation_id": correlation_id,
        });
        sqlx::query(
            r#"
            INSERT INTO audit_logs (
                id, actor_user_id, actor_role, action, resource_type, resource_id,
                request_id, correlation_id, payload, event_hash, created_at
            ) VALUES (
                $1, $2, 'seller', 'sales_plan.created', 'sales_plan', $3,
                $4, $5, $6, $7, NOW()
            )
            "#,
        )
        .bind(Uuid::now_v7())
        .bind(seller_user_id)
        .bind(sales_plan_id)
        .bind(request_id.clone())
        .bind(correlation_id.clone())
        .bind(audit_payload)
        .bind(format!(
            "{:x}",
            Sha256::digest(
                format!(
                    "{sales_plan_id}:{seller_user_id}:sales_plan.created.audit:{:?}",
                    request_id
                )
                .as_bytes()
            )
        ))
        .execute(&mut *tx)
        .await
        .map_err(map_asset_error)?;

        let outbox_payload = serde_json::json!({
            "event_id": Uuid::now_v7(),
            "event_type": "sales_plan.created.v1",
            "schema_version": 1,
            "aggregate_type": "sales_plan",
            "aggregate_id": sales_plan_id,
            "actor_id": seller_user_id,
            "correlation_id": correlation_id,
            "causation_id": request_id,
            "occurred_at": OffsetDateTime::now_utc(),
            "payload": {
                "sales_plan_id": sales_plan_id,
                "sales_plan_version_id": sales_plan_version_id,
                "listing_id": listing_id,
                "seller_id": seller_user_id,
                "asset_id": asset_id,
                "asset_version_id": asset_version_id,
                "billing_model": plan_row.try_get::<String, _>("billing_model").unwrap_or_else(|_| "one_time".to_string()),
                "license_scope": plan_row.try_get::<String, _>("license_scope").unwrap_or_else(|_| "download_once".to_string()),
                "delivery_mode": plan_row.try_get::<String, _>("delivery_mode").unwrap_or_else(|_| "download".to_string()),
                "currency": plan_row.try_get::<String, _>("currency").unwrap_or_else(|_| "CNY".to_string()),
                "price_amount": decimal_to_price_string(price_amount),
                "status": "draft"
            }
        });
        sqlx::query(
            r#"
            INSERT INTO outbox_events (
                id, event_type, event_version, subject, aggregate_type, aggregate_id, actor_user_id,
                correlation_id, causation_id, payload, metadata, status, max_attempts, next_attempt_at, occurred_at, created_at, updated_at
            ) VALUES (
                $1, 'sales_plan.created.v1', 1, $2, 'sales_plan', $3, $4,
                $5, $6, $7, '{}'::jsonb, 'pending', 10, NOW(), NOW(), NOW(), NOW()
            )
            "#,
        )
        .bind(Uuid::now_v7())
        .bind(format!("hermes.{}.sales_plan.created.v1", self.nats_environment))
        .bind(sales_plan_id)
        .bind(seller_user_id)
        .bind(correlation_id)
        .bind(optional_uuid_from_string(&request_id))
        .bind(outbox_payload)
        .execute(&mut *tx)
        .await
        .map_err(map_asset_error)?;

        let result_row = sqlx::query(
            r#"
            SELECT sp.*, spv.id AS active_version_id
            FROM sales_plans sp
            LEFT JOIN sales_plan_versions spv
              ON spv.sales_plan_id = sp.id
             AND spv.version_no = sp.active_version_no
            WHERE sp.id = $1
            LIMIT 1
            "#,
        )
        .bind(sales_plan_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(map_asset_error)?;

        tx.commit().await.map_err(map_asset_error)?;
        row_to_sales_plan_summary(&result_row)
    }

    async fn list_sales_plans_for_listing_seller(
        &self,
        seller_user_id: Uuid,
        listing_id: Uuid,
    ) -> AppAssetResult<Vec<SalesPlanSummary>> {
        let rows = sqlx::query(
            r#"
            SELECT sp.*, spv.id AS active_version_id
            FROM sales_plans sp
            LEFT JOIN sales_plan_versions spv
              ON spv.sales_plan_id = sp.id
             AND spv.version_no = sp.active_version_no
            WHERE sp.seller_id = $1
              AND sp.listing_id = $2
            ORDER BY sp.created_at DESC
            "#,
        )
        .bind(seller_user_id)
        .bind(listing_id)
        .fetch_all(&self.pool)
        .await
        .map_err(map_asset_error)?;
        rows.iter().map(row_to_sales_plan_summary).collect()
    }

    async fn update_sales_plan(
        &self,
        seller_user_id: Uuid,
        sales_plan_id: Uuid,
        req: UpdateSalesPlanRequest,
        request_id: Option<String>,
        correlation_id: Option<String>,
    ) -> AppAssetResult<Option<SalesPlanSummary>> {
        let request_id = normalize_optional_non_empty(request_id);
        let correlation_id =
            normalize_optional_non_empty(correlation_id).or_else(|| request_id.clone());
        let mut tx = self.pool.begin().await.map_err(map_asset_error)?;

        let current_row = sqlx::query("SELECT * FROM sales_plans WHERE id = $1 FOR UPDATE")
            .bind(sales_plan_id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(map_asset_error)?;
        let Some(current_row) = current_row else {
            tx.commit().await.map_err(map_asset_error)?;
            return Ok(None);
        };
        let seller_id: Uuid = current_row
            .try_get("seller_id")
            .map_err(|_| AppAssetError::Internal)?;
        if seller_id != seller_user_id {
            return Err(AppAssetError::Forbidden);
        }
        let listing_id: Uuid = current_row
            .try_get("listing_id")
            .map_err(|_| AppAssetError::Internal)?;
        let listing_status: String =
            sqlx::query_scalar("SELECT status::text FROM listings WHERE id = $1 LIMIT 1")
                .bind(listing_id)
                .fetch_one(&mut *tx)
                .await
                .map_err(map_asset_error)?;
        if listing_status == "archived" || listing_status == "force_unlisted" {
            return Err(AppAssetError::Unprocessable(
                "listing does not allow sales plan changes".to_string(),
            ));
        }

        let currency = req.currency.clone().unwrap_or_else(|| {
            current_row
                .try_get("currency")
                .unwrap_or_else(|_| "CNY".to_string())
        });
        if currency.len() != 3 || currency != currency.to_ascii_uppercase() {
            return Err(AppAssetError::InvalidInput(
                "currency must be uppercase 3-char code".to_string(),
            ));
        }
        let current_price: Decimal = current_row
            .try_get("price_amount")
            .map_err(|_| AppAssetError::Internal)?;
        let price_amount = if let Some(p) = req.price_amount.as_deref() {
            parse_price_amount_decimal(p)?
        } else {
            current_price
        };

        let valid_days = req
            .valid_days
            .or_else(|| current_row.try_get("valid_days").ok());
        let download_limit = req
            .download_limit
            .or_else(|| current_row.try_get("download_limit").ok());
        let api_call_limit = req
            .api_call_limit
            .or_else(|| current_row.try_get("api_call_limit").ok());
        let api_rate_limit_per_minute = req
            .api_rate_limit_per_minute
            .or_else(|| current_row.try_get("api_rate_limit_per_minute").ok());
        if valid_days.is_some_and(|x| x <= 0)
            || download_limit.is_some_and(|x| x < 0)
            || api_call_limit.is_some_and(|x| x < 0)
            || api_rate_limit_per_minute.is_some_and(|x| x < 0)
        {
            return Err(AppAssetError::InvalidInput(
                "invalid sales plan limits".to_string(),
            ));
        }

        let name = req.name.clone().unwrap_or_else(|| {
            current_row
                .try_get("name")
                .unwrap_or_else(|_| "".to_string())
        });
        if name.trim().is_empty() {
            return Err(AppAssetError::InvalidInput("name is required".to_string()));
        }
        let description = req
            .description
            .clone()
            .or_else(|| current_row.try_get("description").ok().flatten());
        let billing_model = req.billing_model.clone().unwrap_or_else(|| {
            current_row
                .try_get::<BillingModel, _>("billing_model")
                .unwrap_or(BillingModel::OneTime)
        });
        let license_scope = req.license_scope.clone().unwrap_or_else(|| {
            current_row
                .try_get::<LicenseScope, _>("license_scope")
                .unwrap_or(LicenseScope::DownloadOnce)
        });
        let delivery_mode = req.delivery_mode.clone().unwrap_or_else(|| {
            current_row
                .try_get::<DeliveryMode, _>("delivery_mode")
                .unwrap_or(DeliveryMode::Download)
        });
        let min_purchase_quantity = req
            .min_purchase_quantity
            .or_else(|| current_row.try_get("min_purchase_quantity").ok())
            .unwrap_or(1)
            .max(1);
        let max_purchase_quantity = req
            .max_purchase_quantity
            .or_else(|| current_row.try_get("max_purchase_quantity").ok());
        let terms = req
            .terms
            .clone()
            .or_else(|| current_row.try_get("terms").ok())
            .unwrap_or_else(|| serde_json::json!({}));
        let status: SalesPlanStatus = current_row
            .try_get("status")
            .map_err(|_| AppAssetError::Internal)?;
        if status == SalesPlanStatus::Archived {
            return Err(AppAssetError::Unprocessable(
                "archived sales plan cannot be updated".to_string(),
            ));
        }

        let active_version_no: i32 = current_row
            .try_get("active_version_no")
            .map_err(|_| AppAssetError::Internal)?;
        let next_version_no = active_version_no + 1;
        let asset_id: Uuid = current_row
            .try_get("asset_id")
            .map_err(|_| AppAssetError::Internal)?;
        let asset_version_id: Uuid = current_row
            .try_get("asset_version_id")
            .map_err(|_| AppAssetError::Internal)?;
        let version_id = Uuid::now_v7();
        let snapshot = serde_json::json!({
            "sales_plan_id": sales_plan_id,
            "listing_id": listing_id,
            "asset_id": asset_id,
            "asset_version_id": asset_version_id,
            "name": name.trim(),
            "description": description,
            "billing_model": billing_model_as_str(&billing_model.clone()),
            "license_scope": license_scope_as_str(&license_scope.clone()),
            "delivery_mode": delivery_mode_as_str(&delivery_mode.clone()),
            "currency": currency,
            "price_amount": decimal_to_price_string(price_amount),
            "valid_days": valid_days,
            "download_limit": download_limit,
            "api_call_limit": api_call_limit,
            "api_rate_limit_per_minute": api_rate_limit_per_minute,
            "terms": terms,
        });
        let snapshot_hash = format!("{:x}", Sha256::digest(snapshot.to_string().as_bytes()));
        sqlx::query(
            r#"
            INSERT INTO sales_plan_versions (
                id, sales_plan_id, version_no, listing_id, asset_id, asset_version_id,
                name, description, billing_model, license_scope, delivery_mode, currency, price_amount,
                valid_days, download_limit, api_call_limit, api_rate_limit_per_minute,
                terms, snapshot_hash, created_by, created_at
            ) VALUES (
                $1, $2, $3, $4, $5, $6,
                $7, $8, $9::billing_model, $10::license_scope, $11::delivery_mode, $12, $13,
                $14, $15, $16, $17,
                $18, $19, $20, NOW()
            )
            "#,
        )
        .bind(version_id)
        .bind(sales_plan_id)
        .bind(next_version_no)
        .bind(listing_id)
        .bind(asset_id)
        .bind(asset_version_id)
        .bind(name.trim())
        .bind(description.as_deref().map(str::trim))
        .bind(billing_model_as_str(&billing_model.clone()))
        .bind(license_scope_as_str(&license_scope.clone()))
        .bind(delivery_mode_as_str(&delivery_mode.clone()))
        .bind(currency.clone())
        .bind(price_amount)
        .bind(valid_days)
        .bind(download_limit)
        .bind(api_call_limit)
        .bind(api_rate_limit_per_minute)
        .bind(terms.clone())
        .bind(snapshot_hash)
        .bind(seller_user_id)
        .execute(&mut *tx)
        .await
        .map_err(map_asset_error)?;

        sqlx::query(
            r#"
            UPDATE sales_plans
            SET name=$2,
                description=$3,
                billing_model=$4::billing_model,
                license_scope=$5::license_scope,
                delivery_mode=$6::delivery_mode,
                currency=$7,
                price_amount=$8,
                valid_days=$9,
                download_limit=$10,
                api_call_limit=$11,
                api_rate_limit_per_minute=$12,
                min_purchase_quantity=$13,
                max_purchase_quantity=$14,
                terms=$15,
                active_version_no=$16,
                updated_by=$17,
                updated_at=NOW(),
                version=version+1
            WHERE id=$1
            "#,
        )
        .bind(sales_plan_id)
        .bind(name.trim())
        .bind(description.as_deref().map(str::trim))
        .bind(billing_model_as_str(&billing_model.clone()))
        .bind(license_scope_as_str(&license_scope.clone()))
        .bind(delivery_mode_as_str(&delivery_mode.clone()))
        .bind(currency.clone())
        .bind(price_amount)
        .bind(valid_days)
        .bind(download_limit)
        .bind(api_call_limit)
        .bind(api_rate_limit_per_minute)
        .bind(min_purchase_quantity)
        .bind(max_purchase_quantity)
        .bind(terms)
        .bind(next_version_no)
        .bind(seller_user_id)
        .execute(&mut *tx)
        .await
        .map_err(map_asset_error)?;

        let event_hash = format!(
            "{:x}",
            Sha256::digest(
                format!(
                    "{sales_plan_id}:{seller_user_id}:sales_plan.updated:{:?}",
                    request_id
                )
                .as_bytes()
            )
        );
        sqlx::query(
            r#"
            INSERT INTO listing_events (
                id, listing_id, sales_plan_id, actor_id, actor_role, action, from_status, to_status,
                comment, metadata, event_hash, request_id, correlation_id, created_at
            ) VALUES (
                $1, $2, $3, $4, 'seller', 'sales_plan.updated', NULL, NULL,
                NULL, '{}'::jsonb, $5, $6, $7, NOW()
            )
            "#,
        )
        .bind(Uuid::now_v7())
        .bind(listing_id)
        .bind(sales_plan_id)
        .bind(seller_user_id)
        .bind(event_hash.clone())
        .bind(optional_uuid_from_string(&request_id))
        .bind(optional_uuid_from_string(&correlation_id))
        .execute(&mut *tx)
        .await
        .map_err(map_asset_error)?;

        let audit_payload = serde_json::json!({
            "listing_id": listing_id,
            "sales_plan_id": sales_plan_id,
            "sales_plan_version_id": version_id,
            "asset_id": asset_id,
            "asset_version_id": asset_version_id,
            "from_status": serde_json::Value::Null,
            "to_status": serde_json::Value::Null,
            "price_amount": decimal_to_price_string(price_amount),
            "currency": currency,
            "billing_model": billing_model_as_str(&billing_model.clone()),
            "license_scope": license_scope_as_str(&license_scope.clone()),
            "delivery_mode": delivery_mode_as_str(&delivery_mode.clone()),
            "request_id": request_id,
            "correlation_id": correlation_id,
        });
        sqlx::query(
            r#"
            INSERT INTO audit_logs (
                id, actor_user_id, actor_role, action, resource_type, resource_id,
                request_id, correlation_id, payload, event_hash, created_at
            ) VALUES (
                $1, $2, 'seller', 'sales_plan.updated', 'sales_plan', $3,
                $4, $5, $6, $7, NOW()
            )
            "#,
        )
        .bind(Uuid::now_v7())
        .bind(seller_user_id)
        .bind(sales_plan_id)
        .bind(request_id.clone())
        .bind(correlation_id.clone())
        .bind(audit_payload)
        .bind(format!(
            "{:x}",
            Sha256::digest(
                format!(
                    "{sales_plan_id}:{seller_user_id}:sales_plan.updated.audit:{:?}",
                    request_id
                )
                .as_bytes()
            )
        ))
        .execute(&mut *tx)
        .await
        .map_err(map_asset_error)?;

        let outbox_payload = serde_json::json!({
            "event_id": Uuid::now_v7(),
            "event_type": "sales_plan.updated.v1",
            "schema_version": 1,
            "aggregate_type": "sales_plan",
            "aggregate_id": sales_plan_id,
            "actor_id": seller_user_id,
            "correlation_id": correlation_id,
            "causation_id": request_id,
            "occurred_at": OffsetDateTime::now_utc(),
            "payload": {
                "sales_plan_id": sales_plan_id,
                "sales_plan_version_id": version_id,
                "listing_id": listing_id,
                "seller_id": seller_user_id,
                "asset_id": asset_id,
                "asset_version_id": asset_version_id,
                "billing_model": billing_model_as_str(&billing_model),
                "license_scope": license_scope_as_str(&license_scope),
                "delivery_mode": delivery_mode_as_str(&delivery_mode),
                "currency": currency,
                "price_amount": decimal_to_price_string(price_amount),
                "status": status
            }
        });
        sqlx::query(
            r#"
            INSERT INTO outbox_events (
                id, event_type, event_version, subject, aggregate_type, aggregate_id, actor_user_id,
                correlation_id, causation_id, payload, metadata, status, max_attempts, next_attempt_at, occurred_at, created_at, updated_at
            ) VALUES (
                $1, 'sales_plan.updated.v1', 1, $2, 'sales_plan', $3, $4,
                $5, $6, $7, '{}'::jsonb, 'pending', 10, NOW(), NOW(), NOW(), NOW()
            )
            "#,
        )
        .bind(Uuid::now_v7())
        .bind(format!("hermes.{}.sales_plan.updated.v1", self.nats_environment))
        .bind(sales_plan_id)
        .bind(seller_user_id)
        .bind(correlation_id)
        .bind(optional_uuid_from_string(&request_id))
        .bind(outbox_payload)
        .execute(&mut *tx)
        .await
        .map_err(map_asset_error)?;

        let result = sqlx::query(
            r#"
            SELECT sp.*, spv.id AS active_version_id
            FROM sales_plans sp
            LEFT JOIN sales_plan_versions spv
              ON spv.sales_plan_id = sp.id
             AND spv.version_no = sp.active_version_no
            WHERE sp.id = $1
            LIMIT 1
            "#,
        )
        .bind(sales_plan_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(map_asset_error)?;

        tx.commit().await.map_err(map_asset_error)?;
        Ok(Some(row_to_sales_plan_summary(&result)?))
    }

    async fn change_sales_plan_status(
        &self,
        seller_user_id: Uuid,
        sales_plan_id: Uuid,
        to_status: SalesPlanStatus,
        request_id: Option<String>,
        correlation_id: Option<String>,
    ) -> AppAssetResult<Option<SalesPlanSummary>> {
        let request_id = normalize_optional_non_empty(request_id);
        let correlation_id =
            normalize_optional_non_empty(correlation_id).or_else(|| request_id.clone());
        let mut tx = self.pool.begin().await.map_err(map_asset_error)?;

        let current = sqlx::query("SELECT * FROM sales_plans WHERE id=$1 FOR UPDATE")
            .bind(sales_plan_id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(map_asset_error)?;
        let Some(current) = current else {
            tx.commit().await.map_err(map_asset_error)?;
            return Ok(None);
        };
        let seller_id: Uuid = current
            .try_get("seller_id")
            .map_err(|_| AppAssetError::Internal)?;
        if seller_id != seller_user_id {
            return Err(AppAssetError::Forbidden);
        }
        let from_status: SalesPlanStatus = current
            .try_get("status")
            .map_err(|_| AppAssetError::Internal)?;
        validate_sales_plan_transition(from_status.clone(), to_status.clone())?;
        let listing_id: Uuid = current
            .try_get("listing_id")
            .map_err(|_| AppAssetError::Internal)?;
        let listing_status: String =
            sqlx::query_scalar("SELECT status::text FROM listings WHERE id=$1 LIMIT 1")
                .bind(listing_id)
                .fetch_one(&mut *tx)
                .await
                .map_err(map_asset_error)?;
        if listing_status == "archived" || listing_status == "force_unlisted" {
            return Err(AppAssetError::Unprocessable(
                "listing does not allow sales plan activation".to_string(),
            ));
        }

        let to_status_str = sales_plan_status_as_str(&to_status.clone());
        let updated = sqlx::query(
            r#"
            UPDATE sales_plans
            SET status = $2::sales_plan_status,
                activated_at = CASE WHEN $2::text = 'active' THEN NOW() ELSE activated_at END,
                paused_at = CASE WHEN $2::text = 'paused' THEN NOW() ELSE paused_at END,
                archived_at = CASE WHEN $2::text = 'archived' THEN NOW() ELSE archived_at END,
                updated_by = $3,
                updated_at = NOW(),
                version = version + 1
            WHERE id = $1
            RETURNING *
            "#,
        )
        .bind(sales_plan_id)
        .bind(to_status_str)
        .bind(seller_user_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(map_asset_error)?;
        let asset_id: Uuid = updated
            .try_get("asset_id")
            .map_err(|_| AppAssetError::Internal)?;
        let asset_version_id: Uuid = updated
            .try_get("asset_version_id")
            .map_err(|_| AppAssetError::Internal)?;
        let active_version_no: i32 = updated
            .try_get("active_version_no")
            .map_err(|_| AppAssetError::Internal)?;
        let active_version_id: Option<Uuid> = sqlx::query_scalar(
            "SELECT id FROM sales_plan_versions WHERE sales_plan_id=$1 AND version_no=$2 LIMIT 1",
        )
        .bind(sales_plan_id)
        .bind(active_version_no)
        .fetch_optional(&mut *tx)
        .await
        .map_err(map_asset_error)?;
        let action = match to_status {
            SalesPlanStatus::Active => "sales_plan.activated",
            SalesPlanStatus::Paused => "sales_plan.paused",
            SalesPlanStatus::Archived => "sales_plan.archived",
            SalesPlanStatus::Draft => "sales_plan.updated",
        };
        let event_hash = format!(
            "{:x}",
            Sha256::digest(
                format!("{sales_plan_id}:{seller_user_id}:{action}:{:?}", request_id).as_bytes()
            )
        );
        sqlx::query(
            r#"
            INSERT INTO listing_events (
                id, listing_id, sales_plan_id, actor_id, actor_role, action, from_status, to_status,
                comment, metadata, event_hash, request_id, correlation_id, created_at
            ) VALUES (
                $1, $2, $3, $4, 'seller', $5, $6, $7,
                NULL, '{}'::jsonb, $8, $9, $10, NOW()
            )
            "#,
        )
        .bind(Uuid::now_v7())
        .bind(listing_id)
        .bind(sales_plan_id)
        .bind(seller_user_id)
        .bind(action)
        .bind(sales_plan_status_as_str(&from_status.clone()))
        .bind(to_status_str)
        .bind(event_hash.clone())
        .bind(optional_uuid_from_string(&request_id))
        .bind(optional_uuid_from_string(&correlation_id))
        .execute(&mut *tx)
        .await
        .map_err(map_asset_error)?;

        let billing_model: BillingModel = updated
            .try_get("billing_model")
            .map_err(|_| AppAssetError::Internal)?;
        let license_scope: LicenseScope = updated
            .try_get("license_scope")
            .map_err(|_| AppAssetError::Internal)?;
        let delivery_mode: DeliveryMode = updated
            .try_get("delivery_mode")
            .map_err(|_| AppAssetError::Internal)?;
        let currency: String = updated
            .try_get("currency")
            .map_err(|_| AppAssetError::Internal)?;
        let price_amount: Decimal = updated
            .try_get("price_amount")
            .map_err(|_| AppAssetError::Internal)?;
        let audit_payload = serde_json::json!({
            "listing_id": listing_id,
            "sales_plan_id": sales_plan_id,
            "sales_plan_version_id": active_version_id,
            "asset_id": asset_id,
            "asset_version_id": asset_version_id,
            "from_status": sales_plan_status_as_str(&from_status),
            "to_status": to_status_str,
            "price_amount": decimal_to_price_string(price_amount),
            "currency": currency,
            "billing_model": billing_model_as_str(&billing_model),
            "license_scope": license_scope_as_str(&license_scope),
            "delivery_mode": delivery_mode_as_str(&delivery_mode),
            "request_id": request_id,
            "correlation_id": correlation_id,
        });
        sqlx::query(
            r#"
            INSERT INTO audit_logs (
                id, actor_user_id, actor_role, action, resource_type, resource_id,
                request_id, correlation_id, payload, event_hash, created_at
            ) VALUES (
                $1, $2, 'seller', $3, 'sales_plan', $4,
                $5, $6, $7, $8, NOW()
            )
            "#,
        )
        .bind(Uuid::now_v7())
        .bind(seller_user_id)
        .bind(action)
        .bind(sales_plan_id)
        .bind(request_id.clone())
        .bind(correlation_id.clone())
        .bind(audit_payload)
        .bind(format!(
            "{:x}",
            Sha256::digest(
                format!(
                    "{sales_plan_id}:{seller_user_id}:{action}.audit:{:?}",
                    request_id
                )
                .as_bytes()
            )
        ))
        .execute(&mut *tx)
        .await
        .map_err(map_asset_error)?;

        let outbox_payload = serde_json::json!({
            "event_id": Uuid::now_v7(),
            "event_type": format!("{action}.v1"),
            "schema_version": 1,
            "aggregate_type": "sales_plan",
            "aggregate_id": sales_plan_id,
            "actor_id": seller_user_id,
            "correlation_id": correlation_id,
            "causation_id": request_id,
            "occurred_at": OffsetDateTime::now_utc(),
            "payload": {
                "sales_plan_id": sales_plan_id,
                "sales_plan_version_id": active_version_id,
                "listing_id": listing_id,
                "seller_id": seller_user_id,
                "asset_id": asset_id,
                "asset_version_id": asset_version_id,
                "billing_model": billing_model_as_str(&billing_model),
                "license_scope": license_scope_as_str(&license_scope),
                "delivery_mode": delivery_mode_as_str(&delivery_mode),
                "currency": currency,
                "price_amount": decimal_to_price_string(price_amount),
                "status": to_status_str
            }
        });
        sqlx::query(
            r#"
            INSERT INTO outbox_events (
                id, event_type, event_version, subject, aggregate_type, aggregate_id, actor_user_id,
                correlation_id, causation_id, payload, metadata, status, max_attempts, next_attempt_at, occurred_at, created_at, updated_at
            ) VALUES (
                $1, $2, 1, $3, 'sales_plan', $4, $5,
                $6, $7, $8, '{}'::jsonb, 'pending', 10, NOW(), NOW(), NOW(), NOW()
            )
            "#,
        )
        .bind(Uuid::now_v7())
        .bind(format!("{action}.v1"))
        .bind(format!("hermes.{}.{}.v1", self.nats_environment, action))
        .bind(sales_plan_id)
        .bind(seller_user_id)
        .bind(correlation_id)
        .bind(optional_uuid_from_string(&request_id))
        .bind(outbox_payload)
        .execute(&mut *tx)
        .await
        .map_err(map_asset_error)?;

        let result = sqlx::query(
            r#"
            SELECT sp.*, spv.id AS active_version_id
            FROM sales_plans sp
            LEFT JOIN sales_plan_versions spv
              ON spv.sales_plan_id = sp.id
             AND spv.version_no = sp.active_version_no
            WHERE sp.id = $1
            LIMIT 1
            "#,
        )
        .bind(sales_plan_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(map_asset_error)?;

        tx.commit().await.map_err(map_asset_error)?;
        Ok(Some(row_to_sales_plan_summary(&result)?))
    }

    async fn get_public_listing_by_id(
        &self,
        listing_id: Uuid,
    ) -> AppAssetResult<Option<ListingSummary>> {
        let row = sqlx::query(
            r#"
            SELECT *
            FROM listings
            WHERE id = $1
              AND status = 'active'
              AND visibility = 'public'
            LIMIT 1
            "#,
        )
        .bind(listing_id)
        .fetch_optional(&self.pool)
        .await
        .map_err(map_asset_error)?;
        row.as_ref().map(row_to_listing_summary).transpose()
    }

    async fn list_public_listing_sales_plans(
        &self,
        listing_id: Uuid,
    ) -> AppAssetResult<Vec<SalesPlanSummary>> {
        let rows = sqlx::query(
            r#"
            SELECT sp.*, spv.id AS active_version_id
            FROM sales_plans sp
            JOIN listings l ON l.id = sp.listing_id
            LEFT JOIN sales_plan_versions spv
              ON spv.sales_plan_id = sp.id
             AND spv.version_no = sp.active_version_no
            WHERE sp.listing_id = $1
              AND sp.status = 'active'
              AND l.status = 'active'
              AND l.visibility = 'public'
            ORDER BY sp.created_at DESC
            "#,
        )
        .bind(listing_id)
        .fetch_all(&self.pool)
        .await
        .map_err(map_asset_error)?;
        rows.iter().map(row_to_sales_plan_summary).collect()
    }

    async fn get_public_sales_plan_by_id(
        &self,
        sales_plan_id: Uuid,
    ) -> AppAssetResult<Option<SalesPlanSummary>> {
        let row = sqlx::query(
            r#"
            SELECT sp.*, spv.id AS active_version_id
            FROM sales_plans sp
            JOIN listings l ON l.id = sp.listing_id
            LEFT JOIN sales_plan_versions spv
              ON spv.sales_plan_id = sp.id
             AND spv.version_no = sp.active_version_no
            WHERE sp.id = $1
              AND sp.status = 'active'
              AND l.status = 'active'
              AND l.visibility = 'public'
            LIMIT 1
            "#,
        )
        .bind(sales_plan_id)
        .fetch_optional(&self.pool)
        .await
        .map_err(map_asset_error)?;
        row.as_ref().map(row_to_sales_plan_summary).transpose()
    }
}

#[async_trait]
impl AssetEventPublisher for SqlxAuthRepositories {
    async fn publish_file_uploaded(&self, input: FileUploadedEventInput) -> AppAssetResult<()> {
        let event_id = Uuid::now_v7();
        let subject = format!("hermes.{}.file.uploaded.v1", self.nats_environment);
        let payload = serde_json::json!({
            "file_id": input.file_id,
            "asset_id": input.asset_id,
            "version_id": input.version_id,
            "owner_user_id": input.owner_user_id,
            "minio_bucket": input.minio_bucket,
            "minio_object_key": input.minio_object_key,
            "minio_etag": input.minio_etag,
            "sha256": input.sha256,
        });
        sqlx::query(
            r#"
            INSERT INTO outbox_events (
                id, event_type, event_version, subject, aggregate_type, aggregate_id, actor_user_id,
                payload, metadata, status, max_attempts, next_attempt_at, occurred_at, created_at, updated_at
            )
            VALUES (
                $1, 'DataAssetFileUploaded', 1, $2, 'data_asset', $3, $4,
                $5, '{}'::jsonb, 'pending', 10, NOW(), NOW(), NOW(), NOW()
            )
            "#,
        )
        .bind(event_id)
        .bind(subject)
        .bind(input.asset_id)
        .bind(input.owner_user_id)
        .bind(payload)
        .execute(&self.pool)
        .await
        .map_err(map_asset_error)?;
        Ok(())
    }

    async fn publish_review_submitted(
        &self,
        asset_id: Uuid,
        version_id: Uuid,
        owner_user_id: Uuid,
    ) -> AppAssetResult<()> {
        self.publish_simple_asset_event(
            "DataAssetReviewSubmitted",
            "asset.review.submitted.v1",
            asset_id,
            version_id,
            owner_user_id,
        )
        .await
    }

    async fn publish_review_approved(
        &self,
        asset_id: Uuid,
        version_id: Uuid,
        reviewer_user_id: Uuid,
    ) -> AppAssetResult<()> {
        self.publish_simple_asset_event(
            "DataAssetReviewApproved",
            "asset.review.approved.v1",
            asset_id,
            version_id,
            reviewer_user_id,
        )
        .await
    }

    async fn publish_review_rejected(
        &self,
        asset_id: Uuid,
        version_id: Uuid,
        reviewer_user_id: Uuid,
    ) -> AppAssetResult<()> {
        self.publish_simple_asset_event(
            "DataAssetReviewRejected",
            "asset.review.rejected.v1",
            asset_id,
            version_id,
            reviewer_user_id,
        )
        .await
    }

    async fn publish_file_upload_completed(
        &self,
        asset_id: Uuid,
        version_id: Uuid,
        file_id: Uuid,
    ) -> AppAssetResult<()> {
        self.publish_simple_asset_event(
            "DataAssetFileUploadCompleted",
            "asset.file.upload_completed.v1",
            asset_id,
            version_id,
            file_id,
        )
        .await
    }

    async fn publish_ingestion_started(
        &self,
        asset_id: Uuid,
        version_id: Uuid,
        file_id: Uuid,
    ) -> AppAssetResult<()> {
        self.publish_simple_asset_event(
            "DataAssetIngestionStarted",
            "asset.ingestion.started.v1",
            asset_id,
            version_id,
            file_id,
        )
        .await
    }

    async fn publish_ingestion_failed(
        &self,
        asset_id: Uuid,
        version_id: Uuid,
        file_id: Uuid,
        error_code: &str,
        error_message: &str,
    ) -> AppAssetResult<()> {
        let event_id = Uuid::now_v7();
        let subject = format!("hermes.{}.file.ingestion.failed.v1", self.nats_environment);
        let payload = serde_json::json!({
            "asset_id": asset_id,
            "version_id": version_id,
            "file_id": file_id,
            "error_code": error_code,
            "error_message": error_message,
        });
        sqlx::query(
            r#"
            INSERT INTO outbox_events (
                id, event_type, event_version, subject, aggregate_type, aggregate_id, actor_user_id,
                payload, metadata, status, max_attempts, next_attempt_at, occurred_at, created_at, updated_at
            )
            VALUES (
                $1, 'DataAssetIngestionFailed', 1, $2, 'data_asset_file', $3, '00000000-0000-0000-0000-000000000000',
                $4, '{}'::jsonb, 'pending', 10, NOW(), NOW(), NOW(), NOW()
            )
            "#,
        )
        .bind(event_id)
        .bind(subject)
        .bind(file_id)
        .bind(payload)
        .execute(&self.pool)
        .await
        .map_err(map_asset_error)?;
        Ok(())
    }

    async fn publish_file_standardized(
        &self,
        asset_id: Uuid,
        version_id: Uuid,
        table_id: Uuid,
        schema_fingerprint: &str,
    ) -> AppAssetResult<()> {
        let event_id = Uuid::now_v7();
        let subject = format!(
            "hermes.{}.asset.file.standardized.v1",
            self.nats_environment
        );
        let payload = serde_json::json!({
            "asset_id": asset_id,
            "version_id": version_id,
            "table_id": table_id,
            "schema_fingerprint": schema_fingerprint,
        });
        sqlx::query(
            r#"
            INSERT INTO outbox_events (
                id, event_type, event_version, subject, aggregate_type, aggregate_id, actor_user_id,
                payload, metadata, status, max_attempts, next_attempt_at, occurred_at, created_at, updated_at
            )
            VALUES (
                $1, 'DataAssetFileStandardized', 1, $2, 'data_asset_table', $3, '00000000-0000-0000-0000-000000000000',
                $4, '{}'::jsonb, 'pending', 10, NOW(), NOW(), NOW(), NOW()
            )
            "#,
        )
        .bind(event_id)
        .bind(subject)
        .bind(table_id)
        .bind(payload)
        .execute(&self.pool)
        .await
        .map_err(map_asset_error)?;
        Ok(())
    }

    async fn publish_iceberg_table_registered(
        &self,
        asset_id: Uuid,
        version_id: Uuid,
        table_id: Uuid,
    ) -> AppAssetResult<()> {
        self.publish_simple_asset_event(
            "DataAssetIcebergTableRegistered",
            "asset.iceberg.table_registered.v1",
            asset_id,
            version_id,
            table_id,
        )
        .await
    }
}

impl SqlxAuthRepositories {
    async fn publish_simple_asset_event(
        &self,
        event_type: &str,
        suffix: &str,
        asset_id: Uuid,
        version_id: Uuid,
        actor_user_id: Uuid,
    ) -> AppAssetResult<()> {
        let event_id = Uuid::now_v7();
        let subject = format!("hermes.{}.{}", self.nats_environment, suffix);
        let payload = serde_json::json!({
            "asset_id": asset_id,
            "version_id": version_id,
            "actor_user_id": actor_user_id,
        });
        sqlx::query(
            r#"
            INSERT INTO outbox_events (
                id, event_type, event_version, subject, aggregate_type, aggregate_id, actor_user_id,
                payload, metadata, status, max_attempts, next_attempt_at, occurred_at, created_at, updated_at
            )
            VALUES (
                $1, $2, 1, $3, 'data_asset', $4, $5,
                $6, '{}'::jsonb, 'pending', 10, NOW(), NOW(), NOW(), NOW()
            )
            "#,
        )
        .bind(event_id)
        .bind(event_type)
        .bind(subject)
        .bind(asset_id)
        .bind(actor_user_id)
        .bind(payload)
        .execute(&self.pool)
        .await
        .map_err(map_asset_error)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use app_assets::{
        AppAssetError, AssetRepository, BillingModel, ChangeRequirementItem, CreateListingRequest,
        CreateSalesPlanRequest, DeliveryMode, LicenseScope, ListingStatus, ListingVisibility,
        NewAssetInput, NewAssetVersionInput, RestoreListingRequest, SalesPlanStatus,
        UpdateSalesPlanRequest,
    };
    use app_auth::{
        AuthAuditRepository, AuthRequestContext, CreateEmailCodeInput, CredentialRepository,
        EmailCodePurpose, EmailCodeRepository, RefreshTokenRepository, UserRepository,
    };
    use infra_config::AppConfig;
    use infra_db::connect_database;
    use sqlx::Row;
    use time::OffsetDateTime;
    use uuid::Uuid;

    use super::{
        SqlxAuthRepositories, build_change_requirements_payload, derive_change_decision_reason,
        map_asset_error_message, validate_listing_transition, validate_sales_plan_transition,
    };

    async fn setup() -> (SqlxAuthRepositories, sqlx::PgPool) {
        let cfg = AppConfig::load().expect("config");
        let db = connect_database(&cfg.database)
            .await
            .expect("db connect should succeed");
        let pool = db.sqlx.expect("sqlx pool should be enabled");
        (SqlxAuthRepositories::new(pool.clone()), pool)
    }

    fn ctx() -> AuthRequestContext {
        AuthRequestContext {
            ip_address: Some("127.0.0.1".to_string()),
            user_agent: Some("repo-tests".to_string()),
            request_id: Some("req-test".to_string()),
        }
    }

    fn uniq(label: &str) -> String {
        format!("{label}-{}", Uuid::now_v7())
    }

    async fn seed_pending_review_case(
        repo: &SqlxAuthRepositories,
        pool: &sqlx::PgPool,
    ) -> (Uuid, Uuid, Uuid, Uuid, Uuid) {
        let seller_email = format!("{}@example.com", uniq("review-seller"));
        let seller = repo
            .create_user(app_auth::NewUserRecord {
                username: uniq("review-seller"),
                email: seller_email.clone(),
                email_normalized: seller_email,
                display_name: "Review Seller".to_string(),
                role: domain_user::UserRole::Seller,
                email_verified_at: OffsetDateTime::now_utc(),
            })
            .await
            .expect("create seller should succeed");
        let admin_email = format!("{}@example.com", uniq("review-admin"));
        let admin = repo
            .create_user(app_auth::NewUserRecord {
                username: uniq("review-admin"),
                email: admin_email.clone(),
                email_normalized: admin_email,
                display_name: "Review Admin".to_string(),
                role: domain_user::UserRole::Admin,
                email_verified_at: OffsetDateTime::now_utc(),
            })
            .await
            .expect("create admin should succeed");

        let asset = repo
            .create_asset(NewAssetInput {
                owner_user_id: seller.id,
                title: "Review Target".to_string(),
                slug: uniq("review-target"),
                description: Some("asset for review lifecycle tests".to_string()),
                category: Some("finance".to_string()),
                tags: vec!["test".to_string()],
            })
            .await
            .expect("create asset should succeed");
        let version = repo
            .create_version(NewAssetVersionInput {
                asset_id: asset.id,
                created_by: seller.id,
                version_label: Some("v1".to_string()),
            })
            .await
            .expect("create version should succeed");

        let review_request_id = Uuid::now_v7();
        let request_hash = format!("hash-{}", Uuid::now_v7());
        sqlx::query(
            r#"
            INSERT INTO asset_review_requests (
                id, asset_id, asset_version_id, seller_id, review_round, status, submitted_by,
                submitted_at, asset_snapshot, request_hash, created_at, updated_at
            )
            VALUES (
                $1, $2, $3, $4, 1, 'pending_review', $4,
                NOW(), '{}'::jsonb, $5, NOW(), NOW()
            )
            "#,
        )
        .bind(review_request_id)
        .bind(asset.id)
        .bind(version.id)
        .bind(seller.id)
        .bind(request_hash)
        .execute(pool)
        .await
        .expect("insert pending review request");

        sqlx::query(
            r#"
            UPDATE data_assets
            SET status='pending_review',
                review_status='pending_review',
                current_version_id=$2,
                current_review_request_id=$3,
                submitted_for_review_at=NOW(),
                review_version=review_version + 1,
                updated_at=NOW()
            WHERE id=$1
            "#,
        )
        .bind(asset.id)
        .bind(version.id)
        .bind(review_request_id)
        .execute(pool)
        .await
        .expect("update asset to pending review");
        sqlx::query(
            "UPDATE data_asset_versions SET status='pending_review', updated_at=NOW() WHERE id=$1",
        )
        .bind(version.id)
        .execute(pool)
        .await
        .expect("update version to pending review");

        (seller.id, admin.id, asset.id, version.id, review_request_id)
    }

    async fn create_user_with_role(
        repo: &SqlxAuthRepositories,
        role: domain_user::UserRole,
        label: &str,
    ) -> Uuid {
        let email = format!("{}@example.com", uniq(label));
        repo.create_user(app_auth::NewUserRecord {
            username: uniq(label),
            email: email.clone(),
            email_normalized: email,
            display_name: format!("{label} user"),
            role,
            email_verified_at: OffsetDateTime::now_utc(),
        })
        .await
        .expect("create user should succeed")
        .id
    }

    async fn seed_approved_asset_version(
        repo: &SqlxAuthRepositories,
        pool: &sqlx::PgPool,
    ) -> (Uuid, Uuid, Uuid) {
        let seller_id =
            create_user_with_role(repo, domain_user::UserRole::Seller, "mk-seller").await;
        let asset = repo
            .create_asset(NewAssetInput {
                owner_user_id: seller_id,
                title: "Market Asset".to_string(),
                slug: uniq("market-asset"),
                description: Some("asset for marketplace tests".to_string()),
                category: Some("finance".to_string()),
                tags: vec!["marketplace".to_string()],
            })
            .await
            .expect("create asset should succeed");
        let version = repo
            .create_version(NewAssetVersionInput {
                asset_id: asset.id,
                created_by: seller_id,
                version_label: Some("v1".to_string()),
            })
            .await
            .expect("create version should succeed");

        sqlx::query(
            r#"
            UPDATE data_assets
            SET status='approved',
                review_status='approved',
                current_version_id=$2,
                approved_at=NOW(),
                updated_at=NOW()
            WHERE id=$1
            "#,
        )
        .bind(asset.id)
        .bind(version.id)
        .execute(pool)
        .await
        .expect("update asset approved");
        sqlx::query(
            r#"
            UPDATE data_asset_versions
            SET status='approved',
                content_fingerprint='content-hash-v1',
                schema_fingerprint='metadata-hash-v1',
                row_count=1000,
                table_count=20,
                updated_at=NOW()
            WHERE id=$1
            "#,
        )
        .bind(version.id)
        .execute(pool)
        .await
        .expect("update version approved");

        (seller_id, asset.id, version.id)
    }

    async fn create_listing_for_approved_asset(
        repo: &SqlxAuthRepositories,
        seller_id: Uuid,
        asset_id: Uuid,
        version_id: Uuid,
        slug: &str,
    ) -> app_assets::ListingSummary {
        repo.create_listing(
            seller_id,
            CreateListingRequest {
                asset_id,
                asset_version_id: version_id,
                title: "Listing Title".to_string(),
                slug: slug.to_string(),
                summary: "Listing Summary".to_string(),
                description: Some("Listing Description".to_string()),
                visibility: ListingVisibility::Private,
                category_id: None,
                tags: vec!["tag1".to_string()],
                cover_object_key: None,
            },
            Some(format!("idem-listing-{slug}")),
            Some(format!("req-{}", Uuid::now_v7())),
            Some(format!("corr-{}", Uuid::now_v7())),
        )
        .await
        .expect("create listing should succeed")
    }

    #[tokio::test]
    async fn create_user_and_credential() {
        let (repo, _) = setup().await;
        let username = uniq("alice");
        let email = format!("{}@example.com", uniq("alice"));
        let user = repo
            .create_user(app_auth::NewUserRecord {
                username,
                email: email.clone(),
                email_normalized: email,
                display_name: "Alice".to_string(),
                role: domain_user::UserRole::Buyer,
                email_verified_at: OffsetDateTime::now_utc(),
            })
            .await
            .expect("create user should succeed");

        repo.upsert_password_hash(user.id, "hash-v1")
            .await
            .expect("upsert credential should succeed");
        let found = repo
            .get_password_hash(user.id)
            .await
            .expect("get credential should succeed");
        assert_eq!(found.as_deref(), Some("hash-v1"));
    }

    #[tokio::test]
    async fn exists_checks_return_true_for_existing_user() {
        let (repo, _) = setup().await;
        let username = uniq("exists-user");
        let email = format!("{}@example.com", uniq("exists-email"));
        let normalized = email.clone();
        repo.create_user(app_auth::NewUserRecord {
            username: username.clone(),
            email,
            email_normalized: normalized.clone(),
            display_name: "Exists User".to_string(),
            role: domain_user::UserRole::Buyer,
            email_verified_at: OffsetDateTime::now_utc(),
        })
        .await
        .expect("create user should succeed");

        let username_exists = repo
            .exists_username(&username)
            .await
            .expect("exists username should succeed");
        let email_exists = repo
            .exists_email_normalized(&normalized)
            .await
            .expect("exists email should succeed");

        assert!(username_exists);
        assert!(email_exists);
    }

    #[tokio::test]
    async fn email_code_consume_flow() {
        let (repo, _) = setup().await;
        let email = format!("{}@example.com", uniq("bob2"));
        let code_hash = uniq("hash-code");
        repo.create_email_code(CreateEmailCodeInput {
            purpose: EmailCodePurpose::Register,
            user_id: None,
            email_normalized: email.clone(),
            email_masked: "b***@example.com".to_string(),
            code_hash: code_hash.clone(),
            challenge_id: None,
            max_attempts: 5,
            expires_at: OffsetDateTime::now_utc() + time::Duration::minutes(5),
            context: ctx(),
        })
        .await
        .expect("create email code should succeed");

        repo.verify_and_consume_email_code(EmailCodePurpose::Register, &email, None, &code_hash)
            .await
            .expect("consume email code should succeed");

        let second = repo
            .verify_and_consume_email_code(EmailCodePurpose::Register, &email, None, &code_hash)
            .await;
        assert!(matches!(
            second,
            Err(app_auth::AppAuthError::InvalidEmailCode)
        ));
    }

    #[tokio::test]
    async fn refresh_token_rotation_flow() {
        let (repo, _) = setup().await;
        let username = uniq("charlie");
        let email = format!("{}@example.com", uniq("charlie"));
        let user = repo
            .create_user(app_auth::NewUserRecord {
                username,
                email: email.clone(),
                email_normalized: email,
                display_name: "Charlie".to_string(),
                role: domain_user::UserRole::Buyer,
                email_verified_at: OffsetDateTime::now_utc(),
            })
            .await
            .expect("create user should succeed");

        let old_hash = uniq("old-hash");
        let new_hash = uniq("new-hash");
        let old = repo
            .create_refresh_token(
                user.id,
                uuid::Uuid::now_v7(),
                &old_hash,
                &ctx(),
                OffsetDateTime::now_utc() + time::Duration::hours(1),
            )
            .await
            .expect("create old refresh should succeed");

        let new_token = repo
            .create_refresh_token(
                user.id,
                old.session_id,
                &new_hash,
                &ctx(),
                OffsetDateTime::now_utc() + time::Duration::hours(1),
            )
            .await
            .expect("create new refresh should succeed");
        repo.revoke_refresh_token(old.id, "rotated", Some(new_token.id))
            .await
            .expect("revoke old refresh should succeed");

        let old_found = repo
            .find_by_token_hash(&old_hash)
            .await
            .expect("find old hash should succeed")
            .expect("old hash should exist");
        assert!(old_found.revoked_at.is_some());
    }

    #[tokio::test]
    async fn auth_audit_insert_and_query() {
        let (repo, _) = setup().await;
        let username = uniq("dora");
        let email = format!("{}@example.com", uniq("dora"));
        let user = repo
            .create_user(app_auth::NewUserRecord {
                username,
                email: email.clone(),
                email_normalized: email,
                display_name: "Dora".to_string(),
                role: domain_user::UserRole::Admin,
                email_verified_at: OffsetDateTime::now_utc(),
            })
            .await
            .expect("create user should succeed");

        repo.append_event(
            Some(user.id),
            "login_succeeded",
            true,
            &ctx(),
            None,
            None,
            Some(serde_json::json!({"k":"v"})),
        )
        .await
        .expect("append audit should succeed");

        let mine = repo
            .list_for_user(user.id, 10)
            .await
            .expect("list mine should succeed");
        assert_eq!(mine.len(), 1);
        assert_eq!(mine[0].event_type, "login_succeeded");

        let all = repo.list_all(10).await.expect("list all should succeed");
        assert!(!all.is_empty());
    }

    #[test]
    fn map_asset_error_message_maps_single_upload_unique_constraint() {
        let err = map_asset_error_message(
            "duplicate key value violates unique constraint \"uq_data_asset_files_asset_version\" (SQLSTATE 23505)",
        );
        assert!(matches!(
            err,
            AppAssetError::Conflict(ref msg)
            if msg == "upload already exists for this asset version"
        ));
    }

    #[test]
    fn map_asset_error_message_maps_slug_conflict() {
        let err = map_asset_error_message(
            "duplicate key value violates unique constraint \"data_assets_slug_key\" (SQLSTATE 23505)",
        );
        assert!(matches!(
            err,
            AppAssetError::Conflict(ref msg) if msg == "slug already exists"
        ));
    }

    #[test]
    fn build_change_requirements_payload_keeps_structured_requirements_and_reason() {
        let payload = build_change_requirements_payload(
            Some("summary".to_string()),
            &[ChangeRequirementItem {
                field: "metadata.description".to_string(),
                message: "provide data source details".to_string(),
            }],
        );
        assert_eq!(payload["reason"], "summary");
        assert_eq!(payload["requirements"][0]["field"], "metadata.description");
        assert_eq!(
            payload["requirements"][0]["message"],
            "provide data source details"
        );
    }

    #[test]
    fn derive_change_decision_reason_falls_back_when_reason_missing() {
        let reason = derive_change_decision_reason(None, Some("add required fields".to_string()));
        assert_eq!(reason, "add required fields");
        let default_reason = derive_change_decision_reason(None, None);
        assert_eq!(default_reason, "See change requirements");
    }

    #[tokio::test]
    async fn suspend_asset_writes_business_audit_log_and_not_auth_audit_log() {
        let (repo, pool) = setup().await;

        let reviewer_email = format!("{}@example.com", uniq("suspend-reviewer"));
        let reviewer = repo
            .create_user(app_auth::NewUserRecord {
                username: uniq("suspend-reviewer"),
                email: reviewer_email.clone(),
                email_normalized: reviewer_email,
                display_name: "Suspend Reviewer".to_string(),
                role: domain_user::UserRole::Admin,
                email_verified_at: OffsetDateTime::now_utc(),
            })
            .await
            .expect("create reviewer user should succeed");

        let owner_email = format!("{}@example.com", uniq("suspend-owner"));
        let owner = repo
            .create_user(app_auth::NewUserRecord {
                username: uniq("suspend-owner"),
                email: owner_email.clone(),
                email_normalized: owner_email,
                display_name: "Suspend Owner".to_string(),
                role: domain_user::UserRole::Seller,
                email_verified_at: OffsetDateTime::now_utc(),
            })
            .await
            .expect("create owner user should succeed");

        let asset = repo
            .create_asset(NewAssetInput {
                owner_user_id: owner.id,
                title: "Suspend Target".to_string(),
                slug: uniq("suspend-target"),
                description: Some("asset for suspend audit test".to_string()),
                category: Some("finance".to_string()),
                tags: vec!["test".to_string()],
            })
            .await
            .expect("create asset should succeed");

        let request_id = format!("req-{}", Uuid::now_v7());
        let correlation_id = format!("corr-{}", Uuid::now_v7());
        let suspended = repo
            .suspend_asset(
                reviewer.id,
                asset.id,
                Some(request_id.clone()),
                Some(correlation_id.clone()),
            )
            .await
            .expect("suspend asset should succeed")
            .expect("suspended asset should exist");
        assert_eq!(suspended.status, "suspended");

        let audit_row = sqlx::query(
            "SELECT action, resource_type, resource_id, request_id, correlation_id FROM audit_logs WHERE request_id = $1 ORDER BY created_at DESC LIMIT 1",
        )
        .bind(&request_id)
        .fetch_one(&pool)
        .await
        .expect("query audit_logs should succeed");
        let action: String = audit_row.get("action");
        let resource_type: String = audit_row.get("resource_type");
        let resource_id: Uuid = audit_row.get("resource_id");
        let logged_request_id: Option<String> = audit_row.get("request_id");
        let logged_correlation_id: Option<String> = audit_row.get("correlation_id");
        assert_eq!(action, "asset.suspended");
        assert_eq!(resource_type, "asset");
        assert_eq!(resource_id, asset.id);
        assert_eq!(logged_request_id.as_deref(), Some(request_id.as_str()));
        assert_eq!(
            logged_correlation_id.as_deref(),
            Some(correlation_id.as_str())
        );

        let auth_audit_count: i64 = sqlx::query_scalar(
            "SELECT COUNT(1)::bigint FROM auth_audit_logs WHERE event_type = 'asset.suspend' AND request_id = $1",
        )
        .bind(&request_id)
        .fetch_one(&pool)
        .await
        .expect("query auth_audit_logs should succeed");
        assert_eq!(auth_audit_count, 0);
    }

    #[tokio::test]
    async fn start_review_moves_request_to_in_review_and_updates_asset() {
        let (repo, pool) = setup().await;
        let (_seller_id, admin_id, asset_id, version_id, review_request_id) =
            seed_pending_review_case(&repo, &pool).await;

        let started = repo
            .start_review(
                admin_id,
                asset_id,
                version_id,
                Some(format!("req-{}", Uuid::now_v7())),
                Some(format!("corr-{}", Uuid::now_v7())),
            )
            .await
            .expect("start review should succeed")
            .expect("start review should return row");
        assert_eq!(started.review_status, "in_review");

        let status: String =
            sqlx::query_scalar("SELECT review_status FROM data_assets WHERE id = $1")
                .bind(asset_id)
                .fetch_one(&pool)
                .await
                .expect("load asset review_status");
        assert_eq!(status, "in_review");

        let started_events: i64 = sqlx::query_scalar(
            "SELECT COUNT(1)::bigint FROM asset_review_events WHERE review_request_id=$1 AND action='started'",
        )
        .bind(review_request_id)
        .fetch_one(&pool)
        .await
        .expect("count started events");
        assert_eq!(started_events, 1);
    }

    #[tokio::test]
    async fn cancel_review_marks_cancelled_and_writes_outbox() {
        let (repo, pool) = setup().await;
        let (seller_id, _admin_id, asset_id, _version_id, review_request_id) =
            seed_pending_review_case(&repo, &pool).await;

        let cancelled = repo
            .cancel_review(
                seller_id,
                asset_id,
                Some(format!("req-{}", Uuid::now_v7())),
                Some(format!("corr-{}", Uuid::now_v7())),
            )
            .await
            .expect("cancel review should succeed")
            .expect("cancel review should return row");
        assert_eq!(cancelled.review_status, "cancelled");

        let row = sqlx::query(
            "SELECT status, review_status, current_review_request_id FROM data_assets WHERE id=$1",
        )
        .bind(asset_id)
        .fetch_one(&pool)
        .await
        .expect("load updated asset");
        let asset_status: String = row.get("status");
        let review_status: Option<String> = row.get("review_status");
        let current_review_request_id: Option<Uuid> = row.get("current_review_request_id");
        assert_eq!(asset_status, "profile_ready");
        assert_eq!(review_status.as_deref(), Some("cancelled"));
        assert!(current_review_request_id.is_none());

        let outbox_count: i64 = sqlx::query_scalar(
            "SELECT COUNT(1)::bigint FROM outbox_events WHERE event_type='asset.review.cancelled.v1' AND payload->>'review_request_id' = $1",
        )
        .bind(review_request_id.to_string())
        .fetch_one(&pool)
        .await
        .expect("count cancel outbox events");
        assert_eq!(outbox_count, 1);
    }

    #[tokio::test]
    async fn review_status_and_history_queries_return_expected_payload() {
        let (repo, pool) = setup().await;
        let (seller_id, _admin_id, asset_id, version_id, review_request_id) =
            seed_pending_review_case(&repo, &pool).await;

        let status = repo
            .get_review_status(seller_id, asset_id)
            .await
            .expect("get review status should succeed")
            .expect("review status should exist");
        assert_eq!(status.asset_id, asset_id);
        assert_eq!(status.asset_status, "pending_review");
        assert!(status.review_version >= 1);
        let current = status.current_review.expect("current review");
        assert_eq!(current.review_request_id, review_request_id);
        assert_eq!(current.status, "pending_review");

        let history = repo
            .list_review_history(seller_id, asset_id)
            .await
            .expect("list review history should succeed");
        assert!(!history.is_empty());
        assert_eq!(history[0].review_request_id, review_request_id);

        let by_asset_version = repo
            .get_review_record(asset_id, version_id)
            .await
            .expect("get by asset/version should succeed")
            .expect("review record should exist");
        let by_request_id = repo
            .get_review_record_by_request_id(review_request_id)
            .await
            .expect("get by request id should succeed")
            .expect("review by request id should exist");
        assert_eq!(by_asset_version.id, by_request_id.id);
    }

    #[tokio::test]
    async fn create_listing_for_approved_asset_writes_audit_event_and_outbox() {
        let (repo, pool) = setup().await;
        let (seller_id, asset_id, version_id) = seed_approved_asset_version(&repo, &pool).await;

        let request_id = format!("req-{}", Uuid::now_v7());
        let listing = repo
            .create_listing(
                seller_id,
                CreateListingRequest {
                    asset_id,
                    asset_version_id: version_id,
                    title: "Approved Listing".to_string(),
                    slug: uniq("approved-listing"),
                    summary: "summary".to_string(),
                    description: Some("desc".to_string()),
                    visibility: ListingVisibility::Private,
                    category_id: None,
                    tags: vec!["phase5".to_string()],
                    cover_object_key: None,
                },
                Some(format!("idem-{}", Uuid::now_v7())),
                Some(request_id.clone()),
                Some(format!("corr-{}", Uuid::now_v7())),
            )
            .await
            .expect("create listing should succeed");
        assert_eq!(listing.status, ListingStatus::Draft);

        let events: i64 = sqlx::query_scalar(
            "SELECT COUNT(1)::bigint FROM listing_events WHERE listing_id = $1 AND action = 'listing.created'",
        )
        .bind(listing.id)
        .fetch_one(&pool)
        .await
        .expect("count listing events");
        assert_eq!(events, 1);

        let audits: i64 = sqlx::query_scalar(
            "SELECT COUNT(1)::bigint FROM audit_logs WHERE resource_type='listing' AND resource_id=$1 AND action='listing.created' AND request_id=$2",
        )
        .bind(listing.id)
        .bind(request_id)
        .fetch_one(&pool)
        .await
        .expect("count audit logs");
        assert_eq!(audits, 1);

        let outbox_count: i64 = sqlx::query_scalar(
            "SELECT COUNT(1)::bigint FROM outbox_events WHERE aggregate_type='listing' AND aggregate_id=$1 AND event_type='listing.created.v1'",
        )
        .bind(listing.id)
        .fetch_one(&pool)
        .await
        .expect("count outbox");
        assert_eq!(outbox_count, 1);
    }

    #[tokio::test]
    async fn create_listing_rejects_non_approved_asset() {
        let (repo, _pool) = setup().await;
        let seller_id =
            create_user_with_role(&repo, domain_user::UserRole::Seller, "mk-non-approved").await;
        let asset = repo
            .create_asset(NewAssetInput {
                owner_user_id: seller_id,
                title: "Draft Asset".to_string(),
                slug: uniq("draft-asset"),
                description: None,
                category: None,
                tags: vec![],
            })
            .await
            .expect("create asset should succeed");
        let version = repo
            .create_version(NewAssetVersionInput {
                asset_id: asset.id,
                created_by: seller_id,
                version_label: Some("v1".to_string()),
            })
            .await
            .expect("create version should succeed");

        let err = repo
            .create_listing(
                seller_id,
                CreateListingRequest {
                    asset_id: asset.id,
                    asset_version_id: version.id,
                    title: "Invalid Listing".to_string(),
                    slug: uniq("invalid-listing"),
                    summary: "summary".to_string(),
                    description: None,
                    visibility: ListingVisibility::Private,
                    category_id: None,
                    tags: vec![],
                    cover_object_key: None,
                },
                None,
                None,
                None,
            )
            .await
            .expect_err("non-approved asset should be rejected");
        assert!(matches!(err, AppAssetError::Unprocessable(_)));
    }

    #[tokio::test]
    async fn create_listing_rejects_other_owner_asset() {
        let (repo, pool) = setup().await;
        let (owner_id, asset_id, version_id) = seed_approved_asset_version(&repo, &pool).await;
        let other_seller_id =
            create_user_with_role(&repo, domain_user::UserRole::Seller, "mk-other").await;

        let err = repo
            .create_listing(
                other_seller_id,
                CreateListingRequest {
                    asset_id,
                    asset_version_id: version_id,
                    title: "Other Seller Listing".to_string(),
                    slug: uniq("other-seller-listing"),
                    summary: "summary".to_string(),
                    description: None,
                    visibility: ListingVisibility::Private,
                    category_id: None,
                    tags: vec![],
                    cover_object_key: None,
                },
                None,
                None,
                None,
            )
            .await
            .expect_err("other seller should be forbidden");
        assert!(matches!(err, AppAssetError::Forbidden));
        assert_ne!(owner_id, other_seller_id);
    }

    #[tokio::test]
    async fn publish_listing_requires_active_sales_plan() {
        let (repo, pool) = setup().await;
        let (seller_id, asset_id, version_id) = seed_approved_asset_version(&repo, &pool).await;
        let listing = create_listing_for_approved_asset(
            &repo,
            seller_id,
            asset_id,
            version_id,
            &uniq("no-plan"),
        )
        .await;

        let err = repo
            .publish_listing(
                seller_id,
                listing.id,
                Some(ListingVisibility::Public),
                Some("go live".to_string()),
                None,
                None,
            )
            .await
            .expect_err("publish without active sales plan should fail");
        assert!(matches!(err, AppAssetError::Unprocessable(_)));
    }

    #[tokio::test]
    async fn publish_listing_succeeds_with_active_sales_plan_and_becomes_publicly_visible() {
        let (repo, pool) = setup().await;
        let (seller_id, asset_id, version_id) = seed_approved_asset_version(&repo, &pool).await;
        let listing = create_listing_for_approved_asset(
            &repo,
            seller_id,
            asset_id,
            version_id,
            &uniq("publish-ok"),
        )
        .await;

        let sales_plan = repo
            .create_sales_plan(
                seller_id,
                listing.id,
                CreateSalesPlanRequest {
                    name: "Pro Plan".to_string(),
                    description: Some("pro".to_string()),
                    billing_model: BillingModel::OneTime,
                    license_scope: LicenseScope::DownloadOnce,
                    delivery_mode: DeliveryMode::Download,
                    currency: "CNY".to_string(),
                    price_amount: "88.123456".to_string(),
                    valid_days: Some(30),
                    download_limit: Some(10),
                    api_call_limit: Some(1000),
                    api_rate_limit_per_minute: Some(10),
                    min_purchase_quantity: Some(1),
                    max_purchase_quantity: Some(10),
                    terms: serde_json::json!({"license":"basic"}),
                },
                Some(format!("idem-plan-{}", Uuid::now_v7())),
                Some(format!("req-{}", Uuid::now_v7())),
                Some(format!("corr-{}", Uuid::now_v7())),
            )
            .await
            .expect("create sales plan should succeed");

        repo.change_sales_plan_status(
            seller_id,
            sales_plan.id,
            SalesPlanStatus::Active,
            Some(format!("req-{}", Uuid::now_v7())),
            Some(format!("corr-{}", Uuid::now_v7())),
        )
        .await
        .expect("activate sales plan should succeed");

        let published = repo
            .publish_listing(
                seller_id,
                listing.id,
                Some(ListingVisibility::Public),
                Some("go live".to_string()),
                Some(format!("req-{}", Uuid::now_v7())),
                Some(format!("corr-{}", Uuid::now_v7())),
            )
            .await
            .expect("publish listing should succeed")
            .expect("published listing should exist");
        assert_eq!(published.status, ListingStatus::Active);
        assert_eq!(published.visibility, ListingVisibility::Public);

        let public_listing = repo
            .get_public_listing_by_id(listing.id)
            .await
            .expect("get public listing should succeed");
        assert!(public_listing.is_some());

        let outbox_count: i64 = sqlx::query_scalar(
            "SELECT COUNT(1)::bigint FROM outbox_events WHERE aggregate_id=$1 AND event_type='listing.published.v1'",
        )
        .bind(listing.id)
        .fetch_one(&pool)
        .await
        .expect("count publish outbox events");
        assert_eq!(outbox_count, 1);
    }

    #[tokio::test]
    async fn second_active_listing_for_same_asset_version_is_rejected() {
        let (repo, pool) = setup().await;
        let (seller_id, asset_id, version_id) = seed_approved_asset_version(&repo, &pool).await;

        let listing1 = create_listing_for_approved_asset(
            &repo,
            seller_id,
            asset_id,
            version_id,
            &uniq("listing-a"),
        )
        .await;
        let listing2 = create_listing_for_approved_asset(
            &repo,
            seller_id,
            asset_id,
            version_id,
            &uniq("listing-b"),
        )
        .await;

        for listing in [listing1.clone(), listing2.clone()] {
            let plan = repo
                .create_sales_plan(
                    seller_id,
                    listing.id,
                    CreateSalesPlanRequest {
                        name: "Plan".to_string(),
                        description: None,
                        billing_model: BillingModel::OneTime,
                        license_scope: LicenseScope::DownloadOnce,
                        delivery_mode: DeliveryMode::Download,
                        currency: "CNY".to_string(),
                        price_amount: "10".to_string(),
                        valid_days: Some(7),
                        download_limit: Some(1),
                        api_call_limit: Some(10),
                        api_rate_limit_per_minute: Some(1),
                        min_purchase_quantity: Some(1),
                        max_purchase_quantity: None,
                        terms: serde_json::json!({}),
                    },
                    None,
                    None,
                    None,
                )
                .await
                .expect("create sales plan");
            repo.change_sales_plan_status(seller_id, plan.id, SalesPlanStatus::Active, None, None)
                .await
                .expect("activate sales plan");
        }

        repo.publish_listing(
            seller_id,
            listing1.id,
            Some(ListingVisibility::Public),
            None,
            None,
            None,
        )
        .await
        .expect("first listing publish should succeed");

        let err = repo
            .publish_listing(
                seller_id,
                listing2.id,
                Some(ListingVisibility::Public),
                None,
                None,
                None,
            )
            .await
            .expect_err("second listing publish should fail");
        assert!(matches!(err, AppAssetError::Conflict(_)));
    }

    #[tokio::test]
    async fn force_unlist_hides_public_listing_and_restore_moves_to_paused() {
        let (repo, _pool) = setup().await;
        let (seller_id, asset_id, version_id) = seed_approved_asset_version(&repo, &_pool).await;
        let admin_id = create_user_with_role(&repo, domain_user::UserRole::Admin, "mk-admin").await;
        let listing = create_listing_for_approved_asset(
            &repo,
            seller_id,
            asset_id,
            version_id,
            &uniq("force-unlist"),
        )
        .await;

        let plan = repo
            .create_sales_plan(
                seller_id,
                listing.id,
                CreateSalesPlanRequest {
                    name: "Force Plan".to_string(),
                    description: None,
                    billing_model: BillingModel::OneTime,
                    license_scope: LicenseScope::DownloadOnce,
                    delivery_mode: DeliveryMode::Download,
                    currency: "CNY".to_string(),
                    price_amount: "66.000001".to_string(),
                    valid_days: Some(15),
                    download_limit: Some(2),
                    api_call_limit: Some(200),
                    api_rate_limit_per_minute: Some(5),
                    min_purchase_quantity: Some(1),
                    max_purchase_quantity: None,
                    terms: serde_json::json!({}),
                },
                None,
                None,
                None,
            )
            .await
            .expect("create plan");
        repo.change_sales_plan_status(seller_id, plan.id, SalesPlanStatus::Active, None, None)
            .await
            .expect("activate plan");
        repo.publish_listing(
            seller_id,
            listing.id,
            Some(ListingVisibility::Public),
            None,
            None,
            None,
        )
        .await
        .expect("publish listing");

        let forced = repo
            .force_unlist_listing(
                admin_id,
                listing.id,
                "policy".to_string(),
                Some(format!("req-{}", Uuid::now_v7())),
                Some(format!("corr-{}", Uuid::now_v7())),
            )
            .await
            .expect("force unlist should succeed")
            .expect("listing should exist");
        assert_eq!(forced.status, ListingStatus::ForceUnlisted);

        let public_listing = repo
            .get_public_listing_by_id(listing.id)
            .await
            .expect("public read should succeed");
        assert!(public_listing.is_none());

        let plans = repo
            .list_sales_plans_for_listing_seller(seller_id, listing.id)
            .await
            .expect("list plans should succeed");
        assert_eq!(plans.len(), 1);
        assert_eq!(plans[0].status, SalesPlanStatus::Paused);

        let restored = repo
            .restore_listing(
                admin_id,
                listing.id,
                RestoreListingRequest {
                    reason: Some("appeal passed".to_string()),
                },
                None,
                None,
            )
            .await
            .expect("restore should succeed")
            .expect("listing should exist");
        assert_eq!(restored.status, ListingStatus::Paused);
    }

    #[tokio::test]
    async fn update_sales_plan_price_creates_new_version_row() {
        let (repo, pool) = setup().await;
        let (seller_id, asset_id, version_id) = seed_approved_asset_version(&repo, &pool).await;
        let listing = create_listing_for_approved_asset(
            &repo,
            seller_id,
            asset_id,
            version_id,
            &uniq("update-plan"),
        )
        .await;

        let created = repo
            .create_sales_plan(
                seller_id,
                listing.id,
                CreateSalesPlanRequest {
                    name: "Starter".to_string(),
                    description: None,
                    billing_model: BillingModel::OneTime,
                    license_scope: LicenseScope::DownloadOnce,
                    delivery_mode: DeliveryMode::Download,
                    currency: "CNY".to_string(),
                    price_amount: "9.990000".to_string(),
                    valid_days: Some(30),
                    download_limit: Some(10),
                    api_call_limit: Some(100),
                    api_rate_limit_per_minute: Some(10),
                    min_purchase_quantity: Some(1),
                    max_purchase_quantity: None,
                    terms: serde_json::json!({}),
                },
                None,
                None,
                None,
            )
            .await
            .expect("create sales plan");

        let updated = repo
            .update_sales_plan(
                seller_id,
                created.id,
                UpdateSalesPlanRequest {
                    name: None,
                    description: None,
                    billing_model: None,
                    license_scope: None,
                    delivery_mode: None,
                    currency: None,
                    price_amount: Some("19.123456".to_string()),
                    valid_days: Some(60),
                    download_limit: None,
                    api_call_limit: None,
                    api_rate_limit_per_minute: None,
                    min_purchase_quantity: None,
                    max_purchase_quantity: None,
                    terms: None,
                },
                Some(format!("req-{}", Uuid::now_v7())),
                Some(format!("corr-{}", Uuid::now_v7())),
            )
            .await
            .expect("update sales plan")
            .expect("updated row should exist");
        assert_eq!(updated.active_version_no, 2);
        assert_eq!(updated.price_amount, "19.123456");

        let version_rows: i64 = sqlx::query_scalar(
            "SELECT COUNT(1)::bigint FROM sales_plan_versions WHERE sales_plan_id=$1",
        )
        .bind(created.id)
        .fetch_one(&pool)
        .await
        .expect("count plan versions");
        assert_eq!(version_rows, 2);
    }

    #[test]
    fn listing_status_transition_rules_match_phase5() {
        assert!(validate_listing_transition(ListingStatus::Draft, ListingStatus::Active).is_ok());
        assert!(validate_listing_transition(ListingStatus::Draft, ListingStatus::Archived).is_ok());
        assert!(validate_listing_transition(ListingStatus::Active, ListingStatus::Paused).is_ok());
        assert!(
            validate_listing_transition(ListingStatus::Active, ListingStatus::Archived).is_ok()
        );
        assert!(
            validate_listing_transition(ListingStatus::Active, ListingStatus::ForceUnlisted)
                .is_ok()
        );
        assert!(validate_listing_transition(ListingStatus::Paused, ListingStatus::Active).is_ok());
        assert!(
            validate_listing_transition(ListingStatus::Paused, ListingStatus::Archived).is_ok()
        );
        assert!(
            validate_listing_transition(ListingStatus::Paused, ListingStatus::ForceUnlisted)
                .is_ok()
        );
        assert!(
            validate_listing_transition(ListingStatus::ForceUnlisted, ListingStatus::Paused)
                .is_ok()
        );
        assert!(
            validate_listing_transition(ListingStatus::Archived, ListingStatus::Active).is_err()
        );
    }

    #[test]
    fn sales_plan_status_transition_rules_match_phase5() {
        assert!(
            validate_sales_plan_transition(SalesPlanStatus::Draft, SalesPlanStatus::Active).is_ok()
        );
        assert!(
            validate_sales_plan_transition(SalesPlanStatus::Draft, SalesPlanStatus::Archived)
                .is_ok()
        );
        assert!(
            validate_sales_plan_transition(SalesPlanStatus::Active, SalesPlanStatus::Paused)
                .is_ok()
        );
        assert!(
            validate_sales_plan_transition(SalesPlanStatus::Active, SalesPlanStatus::Archived)
                .is_ok()
        );
        assert!(
            validate_sales_plan_transition(SalesPlanStatus::Paused, SalesPlanStatus::Active)
                .is_ok()
        );
        assert!(
            validate_sales_plan_transition(SalesPlanStatus::Paused, SalesPlanStatus::Archived)
                .is_ok()
        );
        assert!(
            validate_sales_plan_transition(SalesPlanStatus::Archived, SalesPlanStatus::Active)
                .is_err()
        );
    }

    #[test]
    fn map_asset_error_message_maps_listing_slug_conflict() {
        let err = map_asset_error_message(
            "duplicate key value violates unique constraint \"uq_listings_slug\" (SQLSTATE 23505)",
        );
        assert!(matches!(
            err,
            AppAssetError::Conflict(ref msg) if msg == "listing slug already exists"
        ));
    }

    #[test]
    fn map_asset_error_message_maps_active_listing_per_version_conflict() {
        let err = map_asset_error_message(
            "duplicate key value violates unique constraint \"uq_listings_one_active_per_asset_version\" (SQLSTATE 23505)",
        );
        assert!(matches!(
            err,
            AppAssetError::Conflict(ref msg)
            if msg == "active listing already exists for this asset version"
        ));
    }
}
