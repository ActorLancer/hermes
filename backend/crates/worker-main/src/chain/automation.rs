use app_worker::{EventHandler, HandlerContext, HandlerError, HandlerResult};
use async_trait::async_trait;
use domain_events::EventEnvelope;
use serde_json::json;
use uuid::Uuid;

use super::ChainHandlerServices;

#[derive(Clone)]
pub struct ChainAutomationSchedulerHandler {
    services: ChainHandlerServices,
}

#[derive(Clone)]
pub struct ChainAutomationExecutorHandler {
    services: ChainHandlerServices,
}

impl ChainAutomationSchedulerHandler {
    pub fn new(services: ChainHandlerServices) -> Self {
        Self { services }
    }
}

impl ChainAutomationExecutorHandler {
    pub fn new(services: ChainHandlerServices) -> Self {
        Self { services }
    }
}

#[async_trait]
impl EventHandler for ChainAutomationSchedulerHandler {
    fn name(&self) -> &'static str {
        "chain-automation-scheduler"
    }

    fn interested_subjects(&self) -> &'static [&'static str] {
        &[
            "hermes.*.chain.anchor.confirmed.v1",
            "hermes.*.chain.anchor.failed.v1",
        ]
    }

    async fn handle(
        &self,
        _ctx: HandlerContext,
        event: EventEnvelope,
    ) -> Result<HandlerResult, HandlerError> {
        let anchor_id = event
            .payload
            .get("anchor_id")
            .and_then(|v| v.as_str())
            .and_then(|v| Uuid::parse_str(v).ok())
            .ok_or_else(|| HandlerError::InvalidPayload("missing anchor_id".to_string()))?;
        let network_id = self.services.ensure_network_id().await?;

        let action_type = if event.event_type == "chain.anchor.confirmed.v1" {
            "anchor_audit_batch"
        } else {
            "revoke_disputed_license"
        };

        let action_id: Uuid = sqlx::query_scalar(
            r#"
            INSERT INTO chain_automation_actions (
                id, network_id, action_type,
                target_type, target_id, target_uid_hash,
                payload, payload_hash, status,
                executable_after, expires_at,
                anchor_id, tx_hash,
                idempotency_key, created_at, updated_at
            ) VALUES (
                gen_random_uuid(), $1, $2,
                'chain_anchor', $3, $4,
                $5, $6, 'scheduled',
                NOW(), NULL,
                $3, NULL,
                $7, NOW(), NOW()
            )
            ON CONFLICT (idempotency_key)
            DO UPDATE SET updated_at = NOW()
            RETURNING id
            "#,
        )
        .bind(network_id)
        .bind(action_type)
        .bind(anchor_id)
        .bind(format!("0x{}", hex::encode(anchor_id.as_bytes())))
        .bind(json!({
            "anchor_id": anchor_id,
            "trigger_event": event.event_type,
        }))
        .bind(format!("0x{}", hex::encode(anchor_id.as_bytes())))
        .bind(format!("automation:{}:{}", action_type, anchor_id))
        .fetch_one(self.services.repo.pool())
        .await
        .map_err(|e| HandlerError::Transient(e.to_string()))?;

        self.services
            .emit_chain_outbox(
                "chain.automation.scheduled.v1",
                "chain_automation_action",
                Some(action_id),
                json!({
                    "action_id": action_id,
                    "anchor_id": anchor_id,
                    "action_type": action_type,
                }),
            )
            .await?;

        ChainHandlerServices::ok(json!({
            "action_id": action_id,
            "status": "scheduled",
        }))
    }
}

#[async_trait]
impl EventHandler for ChainAutomationExecutorHandler {
    fn name(&self) -> &'static str {
        "chain-automation-executor"
    }

    fn interested_subjects(&self) -> &'static [&'static str] {
        &["hermes.*.chain.automation.scheduled.v1"]
    }

    async fn handle(
        &self,
        _ctx: HandlerContext,
        event: EventEnvelope,
    ) -> Result<HandlerResult, HandlerError> {
        let action_id = event
            .payload
            .get("action_id")
            .and_then(|v| v.as_str())
            .and_then(|v| Uuid::parse_str(v).ok())
            .ok_or_else(|| HandlerError::InvalidPayload("missing action_id".to_string()))?;

        sqlx::query(
            r#"
            UPDATE chain_automation_actions
            SET status='executed',
                updated_at=NOW()
            WHERE id=$1
            "#,
        )
        .bind(action_id)
        .execute(self.services.repo.pool())
        .await
        .map_err(|e| HandlerError::Transient(e.to_string()))?;

        self.services
            .emit_chain_outbox(
                "chain.automation.executed.v1",
                "chain_automation_action",
                Some(action_id),
                json!({
                    "action_id": action_id,
                    "status": "executed",
                }),
            )
            .await?;

        ChainHandlerServices::ok(json!({
            "action_id": action_id,
            "status": "executed",
        }))
    }
}
