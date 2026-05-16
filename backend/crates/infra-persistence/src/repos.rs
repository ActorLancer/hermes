use async_trait::async_trait;
use sha2::{Digest, Sha256};
use sqlx::{PgPool, Row};
use time::OffsetDateTime;
use uuid::Uuid;

use app_assets::{
    AppAssetError, AppAssetResult, AssetEventPublisher, AssetFileSummary, AssetRepository,
    AssetSummary, AssetVersionSummary, CompleteAssetFileInput, FileUploadedEventInput,
    IngestionJobSummary, NewAssetFileInput, NewAssetInput, NewAssetVersionInput,
    PublicAssetSummary, QualityProfileSummary, ReviewRecordSummary, TableSummary,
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
    let msg = err.to_string();
    if msg.contains("data_assets_slug_key") {
        AppAssetError::Conflict("slug already exists".to_string())
    } else if msg.contains("duplicate key value") {
        AppAssetError::Conflict("duplicate key".to_string())
    } else {
        AppAssetError::Internal
    }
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
            RETURNING id, asset_id, asset_version_id, COALESCE(reviewer_id, submitted_by) AS reviewer_user_id,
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
        .bind(correlation_id.clone())
        .bind(request_id.clone())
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
        .bind(request_id)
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
        let row = sqlx::query(
            r#"
            UPDATE asset_review_requests
            SET reviewer_id=$1,
                status='approved',
                decision_reason=$2,
                decided_at=NOW(),
                updated_at=NOW()
            WHERE asset_id=$3
              AND asset_version_id=$4
              AND status IN ('pending_review', 'in_review')
            RETURNING
                id, asset_id, asset_version_id AS version_id, seller_id, COALESCE(reviewer_id, submitted_by) AS reviewer_user_id,
                status AS review_status, decision_reason AS review_comment, decision_reason AS rejection_reason,
                submitted_at, decided_at AS reviewed_at, created_at, review_round
            "#,
        )
        .bind(reviewer_user_id)
        .bind(comment.clone())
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
            let seller_id: Uuid = review_row
                .try_get("seller_id")
                .map_err(|_| AppAssetError::Internal)?;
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
                    'pending_review', 'approved', $6, '{}'::jsonb, $7, $8, $9, NOW()
                )
                "#,
            )
            .bind(Uuid::now_v7())
            .bind(review_request_id)
            .bind(asset_id)
            .bind(version_id)
            .bind(reviewer_user_id)
            .bind(comment.clone())
            .bind(event_hash)
            .bind(correlation_id.clone())
            .bind(request_id.clone())
            .execute(&mut *tx)
            .await
            .map_err(map_asset_error)?;

            let audit_payload = serde_json::json!({
                "asset_id": asset_id,
                "asset_version_id": version_id,
                "review_request_id": review_request_id,
                "from_status": "pending_review",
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
            .bind(request_id.clone())
            .bind(payload)
            .execute(&mut *tx)
            .await
            .map_err(map_asset_error)?;
        }
        tx.commit().await.map_err(map_asset_error)?;
        row.as_ref().map(row_to_review_summary).transpose()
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
        let row = sqlx::query(
            r#"
            UPDATE asset_review_requests
            SET reviewer_id=$1,
                status='rejected',
                decision_reason=$3,
                decided_at=NOW(),
                updated_at=NOW()
            WHERE asset_id=$4
              AND asset_version_id=$5
              AND status IN ('pending_review', 'in_review')
            RETURNING
                id, asset_id, asset_version_id AS version_id, seller_id, COALESCE(reviewer_id, submitted_by) AS reviewer_user_id,
                status AS review_status, decision_reason AS review_comment, decision_reason AS rejection_reason,
                submitted_at, decided_at AS reviewed_at, created_at, review_round
            "#,
        )
        .bind(reviewer_user_id)
        .bind(comment.clone())
        .bind(rejection_reason.clone())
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
            let seller_id: Uuid = review_row
                .try_get("seller_id")
                .map_err(|_| AppAssetError::Internal)?;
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
                    'pending_review', 'rejected', $6, '{}'::jsonb, $7, $8, $9, NOW()
                )
                "#,
            )
            .bind(Uuid::now_v7())
            .bind(review_request_id)
            .bind(asset_id)
            .bind(version_id)
            .bind(reviewer_user_id)
            .bind(comment.clone())
            .bind(event_hash)
            .bind(correlation_id.clone())
            .bind(request_id.clone())
            .execute(&mut *tx)
            .await
            .map_err(map_asset_error)?;

            let audit_payload = serde_json::json!({
                "asset_id": asset_id,
                "asset_version_id": version_id,
                "review_request_id": review_request_id,
                "from_status": "pending_review",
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
            .bind(request_id.clone())
            .bind(payload)
            .execute(&mut *tx)
            .await
            .map_err(map_asset_error)?;
        }

        tx.commit().await.map_err(map_asset_error)?;
        row.as_ref().map(row_to_review_summary).transpose()
    }

    async fn request_changes_review(
        &self,
        reviewer_user_id: Uuid,
        asset_id: Uuid,
        version_id: Uuid,
        comment: Option<String>,
        change_requirements: String,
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
        let row = sqlx::query(
            r#"
            UPDATE asset_review_requests
            SET reviewer_id=$1,
                status='changes_requested',
                decision_reason=$3,
                change_requirements=jsonb_build_object('requirements', $3),
                decided_at=NOW(),
                updated_at=NOW()
            WHERE asset_id=$4
              AND asset_version_id=$5
              AND status IN ('pending_review', 'in_review')
            RETURNING
                id, asset_id, asset_version_id AS version_id, seller_id, COALESCE(reviewer_id, submitted_by) AS reviewer_user_id,
                status AS review_status, decision_reason AS review_comment, decision_reason AS rejection_reason,
                submitted_at, decided_at AS reviewed_at, created_at, review_round
            "#,
        )
        .bind(reviewer_user_id)
        .bind(comment.clone())
        .bind(change_requirements.clone())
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
            let seller_id: Uuid = review_row
                .try_get("seller_id")
                .map_err(|_| AppAssetError::Internal)?;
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
                    'pending_review', 'changes_requested', $6, '{}'::jsonb, $7, $8, $9, NOW()
                )
                "#,
            )
            .bind(Uuid::now_v7())
            .bind(review_request_id)
            .bind(asset_id)
            .bind(version_id)
            .bind(reviewer_user_id)
            .bind(comment.clone())
            .bind(event_hash)
            .bind(correlation_id.clone())
            .bind(request_id.clone())
            .execute(&mut *tx)
            .await
            .map_err(map_asset_error)?;

            let audit_payload = serde_json::json!({
                "asset_id": asset_id,
                "asset_version_id": version_id,
                "review_request_id": review_request_id,
                "from_status": "pending_review",
                "to_status": "changes_requested",
                "decision_reason": change_requirements,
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
                "decision_reason": change_requirements,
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
            .bind(request_id.clone())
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
    ) -> AppAssetResult<Option<AssetSummary>> {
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
            let meta = serde_json::json!({
                "action": "suspend_asset",
                "asset_id": asset_id,
                "reviewer_user_id": reviewer_user_id,
            });
            sqlx::query(
                r#"
                INSERT INTO auth_audit_logs (
                    id, user_id, event_type, success, metadata, created_at
                ) VALUES ($1, $2, 'asset.suspend', true, $3, NOW())
                "#,
            )
            .bind(Uuid::now_v7())
            .bind(reviewer_user_id)
            .bind(meta)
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
    use app_auth::{
        AuthAuditRepository, AuthRequestContext, CreateEmailCodeInput, CredentialRepository,
        EmailCodePurpose, EmailCodeRepository, RefreshTokenRepository, UserRepository,
    };
    use infra_config::AppConfig;
    use infra_db::connect_database;
    use time::OffsetDateTime;
    use uuid::Uuid;

    use super::SqlxAuthRepositories;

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
}
