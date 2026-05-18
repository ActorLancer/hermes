use async_trait::async_trait;
use time::OffsetDateTime;
use uuid::Uuid;

use app_auth::{AppAuthError, AppAuthResult, NewUserRecord, UserAuthRecord, UserRepository};

use crate::repos::repository::SqlxAuthRepositories;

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
