use async_trait::async_trait;
use uuid::Uuid;

use app_auth::{AppAuthError, AppAuthResult, CredentialRepository};

use crate::repos::repository::SqlxAuthRepositories;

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
