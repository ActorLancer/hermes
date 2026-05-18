use async_trait::async_trait;
use sqlx::Row;
use time::OffsetDateTime;
use uuid::Uuid;

use app_auth::{
    AppAuthError, AppAuthResult, AuthRequestContext, RefreshTokenRecord, RefreshTokenRepository,
};

use crate::repos::repository::SqlxAuthRepositories;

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
