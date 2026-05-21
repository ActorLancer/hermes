use app_worker::{EventHandler, HandlerContext, HandlerError, HandlerResult};
use async_trait::async_trait;
use domain_events::EventEnvelope;
use serde_json::json;
use sha2::{Digest, Sha256};
use uuid::Uuid;

pub struct AuditAppendHandler {
    pool: sqlx::PgPool,
}

impl AuditAppendHandler {
    pub fn new(pool: sqlx::PgPool) -> Self {
        Self { pool }
    }
}

#[async_trait]
impl EventHandler for AuditAppendHandler {
    fn name(&self) -> &'static str {
        "audit-append-handler"
    }

    fn interested_subjects(&self) -> &'static [&'static str] {
        &["hermes.*.audit.log.created.v1"]
    }

    async fn handle(
        &self,
        _ctx: HandlerContext,
        event: EventEnvelope,
    ) -> Result<HandlerResult, HandlerError> {
        let action = event
            .payload
            .get("action")
            .and_then(|v| v.as_str())
            .map(ToOwned::to_owned)
            .unwrap_or_else(|| event.event_type.trim_end_matches(".v1").to_string());
        let resource_type = event
            .payload
            .get("resource_type")
            .and_then(|v| v.as_str())
            .or(event.aggregate_type.as_deref())
            .unwrap_or("unknown")
            .to_string();
        let resource_id = event
            .payload
            .get("resource_id")
            .and_then(|v| v.as_str())
            .and_then(|v| Uuid::parse_str(v).ok())
            .or(event.aggregate_id);
        let actor_user_id = event
            .payload
            .get("actor_user_id")
            .and_then(|v| v.as_str())
            .and_then(|v| Uuid::parse_str(v).ok())
            .or(event.actor_user_id);
        let actor_role = event
            .payload
            .get("actor_role")
            .and_then(|v| v.as_str())
            .map(ToOwned::to_owned);
        let request_id = event
            .payload
            .get("request_id")
            .and_then(|v| v.as_str())
            .map(ToOwned::to_owned)
            .or_else(|| {
                event
                    .metadata
                    .get("request_id")
                    .and_then(|v| v.as_str())
                    .map(ToOwned::to_owned)
            });
        let correlation_id = event.correlation_id.clone().or_else(|| {
            event
                .payload
                .get("correlation_id")
                .and_then(|v| v.as_str())
                .map(ToOwned::to_owned)
        });

        let payload = event
            .payload
            .get("payload")
            .cloned()
            .unwrap_or_else(|| event.payload.clone());
        let event_hash = event
            .payload
            .get("event_hash")
            .and_then(|v| v.as_str())
            .map(ToOwned::to_owned)
            .unwrap_or_else(|| {
                let mut hasher = Sha256::new();
                hasher.update(event.event_id.as_bytes());
                hasher.update(action.as_bytes());
                hasher.update(resource_type.as_bytes());
                hasher.update(payload.to_string().as_bytes());
                hex::encode(hasher.finalize())
            });

        let inserted = sqlx::query(
            r#"
            INSERT INTO audit_logs (
                id, actor_user_id, actor_role, action, resource_type, resource_id,
                request_id, correlation_id, payload, event_hash, created_at
            ) VALUES (
                $1, $2, $3, $4, $5, $6,
                $7, $8, $9, $10, NOW()
            )
            ON CONFLICT (event_hash) DO NOTHING
            RETURNING id
            "#,
        )
        .bind(Uuid::now_v7())
        .bind(actor_user_id)
        .bind(actor_role)
        .bind(&action)
        .bind(&resource_type)
        .bind(resource_id)
        .bind(request_id)
        .bind(correlation_id)
        .bind(payload)
        .bind(event_hash)
        .fetch_optional(&self.pool)
        .await
        .map_err(|e| HandlerError::Transient(e.to_string()))?;

        Ok(HandlerResult::Succeeded(json!({
            "inserted": inserted.is_some(),
            "action": action,
            "resource_type": resource_type,
        })))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn handler_subject_contract_is_stable() {
        let handler = AuditAppendHandler {
            pool: sqlx::postgres::PgPoolOptions::new()
                .connect_lazy("postgres://localhost/invalid")
                .expect("lazy pool"),
        };
        assert_eq!(
            handler.interested_subjects(),
            ["hermes.*.audit.log.created.v1"]
        );
    }
}
