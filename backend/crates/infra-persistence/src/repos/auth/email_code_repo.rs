use async_trait::async_trait;
use sqlx::Row;
use time::OffsetDateTime;
use uuid::Uuid;

use app_auth::{
    AppAuthError, AppAuthResult, CreateEmailCodeInput, EmailCodePurpose, EmailCodeRepository,
};

use crate::repos::repository::SqlxAuthRepositories;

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
