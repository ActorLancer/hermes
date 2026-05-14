use async_trait::async_trait;
use sqlx::{PgPool, Row};
use time::OffsetDateTime;
use uuid::Uuid;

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
}

impl SqlxAuthRepositories {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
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
        sqlx::query(
            r#"
            INSERT INTO auth_audit_logs (
                id, user_id, event_type, success,
                failure_code, failure_message,
                ip_address, user_agent, request_id,
                metadata, created_at
            ) VALUES (
                $1, $2, $3, $4,
                $5, $6,
                $7, $8, $9,
                $10, NOW()
            )
            "#,
        )
        .bind(Uuid::now_v7())
        .bind(user_id)
        .bind(event_type)
        .bind(success)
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
