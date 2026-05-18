use async_trait::async_trait;
use sqlx::Row;
use time::OffsetDateTime;
use uuid::Uuid;

use app_auth::{
    AppAuthError, AppAuthResult, AuthWorkflowTxRepository, ChangePasswordTxInput,
    LoginVerifyTxInput, LogoutTxInput, PasswordResetTxInput, RefreshRotateTxInput,
    RefreshTokenRecord, RegisterTxInput, UserAuthRecord,
};

use crate::repos::repository::SqlxAuthRepositories;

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

        let create_wallet_on_register = std::env::var("MOCK_CREATE_WALLET_ON_REGISTER")
            .ok()
            .map(|v| matches!(v.as_str(), "1" | "true" | "TRUE" | "yes" | "YES"))
            .unwrap_or(true);
        if create_wallet_on_register {
            let currency = std::env::var("PAYMENT_CURRENCY")
                .ok()
                .unwrap_or_else(|| "CNY".to_string())
                .to_ascii_uppercase();
            let default_balance = match user.role {
                domain_user::UserRole::Buyer => std::env::var("MOCK_BUYER_DEFAULT_BALANCE")
                    .ok()
                    .unwrap_or_else(|| "100000.00".to_string()),
                domain_user::UserRole::Seller => std::env::var("MOCK_SELLER_DEFAULT_BALANCE")
                    .ok()
                    .unwrap_or_else(|| "0.00".to_string()),
                domain_user::UserRole::Admin => std::env::var("MOCK_ADMIN_DEFAULT_BALANCE")
                    .ok()
                    .unwrap_or_else(|| "0.00".to_string()),
            };

            let wallet_id = Uuid::now_v7();
            sqlx::query(
                r#"
                INSERT INTO user_wallets (
                    id, user_id, currency, available_balance, frozen_balance,
                    total_income, total_expense, version, created_at, updated_at
                ) VALUES ($1, $2, $3, $4, 0, 0, 0, 0, NOW(), NOW())
                ON CONFLICT (user_id, currency) DO NOTHING
                "#,
            )
            .bind(wallet_id)
            .bind(user.id)
            .bind(&currency)
            .bind(&default_balance)
            .execute(&mut *tx)
            .await
            .map_err(|_| AppAuthError::Internal)?;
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
