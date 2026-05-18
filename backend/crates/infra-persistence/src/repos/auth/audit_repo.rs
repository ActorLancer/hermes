use async_trait::async_trait;
use sha2::{Digest, Sha256};
use sqlx::Row;
use time::OffsetDateTime;
use uuid::Uuid;

use app_auth::{
    AppAuthError, AppAuthResult, AuthAuditLogItem, AuthAuditRepository, AuthRequestContext,
};

use crate::repos::repository::SqlxAuthRepositories;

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
