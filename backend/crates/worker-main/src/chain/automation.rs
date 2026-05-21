use app_worker::{EventHandler, HandlerContext, HandlerError, HandlerResult};
use async_trait::async_trait;
use domain_events::EventEnvelope;
use infra_chain_merkle::ChainHashDomain;
use infra_chain_postgres::{CreateAnchorInput, CreateAnchorJobInput};
use serde_json::json;
use time::{Duration as TimeDuration, OffsetDateTime};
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
        let anchor = self
            .services
            .repo
            .get_anchor(anchor_id)
            .await
            .map_err(|e| HandlerError::Transient(e.to_string()))?
            .ok_or_else(|| HandlerError::InvalidPayload(format!("anchor {anchor_id} not found")))?;

        let Some(action_type) = map_action_type(&event.event_type, &anchor) else {
            return Ok(HandlerResult::Skipped(format!(
                "no automation action mapped for anchor_type={} subject_type={} event_type={}",
                anchor.anchor_type, anchor.subject_type, event.event_type
            )));
        };

        let payload = json!({
            "anchor_id": anchor.id,
            "anchor_type": anchor.anchor_type,
            "subject_type": anchor.subject_type,
            "subject_id": anchor.subject_id,
            "trigger_event": event.event_type,
        });
        let payload_hash = self
            .services
            .payload_hash_service
            .payload_hash(ChainHashDomain::Audit, "automation_payload", &payload)
            .map_err(|e| HandlerError::Transient(e.to_string()))?;

        let target_uid_hash = self.services.subject_hash_service.hash_uuid(
            ChainHashDomain::Audit,
            "automation_target",
            anchor.subject_id,
        );
        let expires_at = OffsetDateTime::now_utc() + TimeDuration::days(7);
        let network_id = self.services.ensure_network_id().await?;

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
                $3, $4, $5,
                $6, $7, 'scheduled',
                NOW(), $8,
                $9, NULL,
                $10, NOW(), NOW()
            )
            ON CONFLICT (idempotency_key)
            DO UPDATE SET updated_at = NOW()
            RETURNING id
            "#,
        )
        .bind(network_id)
        .bind(action_type)
        .bind(anchor.subject_type)
        .bind(anchor.subject_id)
        .bind(target_uid_hash)
        .bind(payload)
        .bind(payload_hash)
        .bind(expires_at)
        .bind(anchor.id)
        .bind(format!(
            "automation:{}:{}:{}",
            action_type, anchor.subject_id, event.event_id
        ))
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
                    "anchor_id": anchor.id,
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
        &[
            "hermes.*.chain.automation.scheduled.v1",
            "hermes.*.chain.automation.execute.tick.v1",
        ]
    }

    async fn handle(
        &self,
        _ctx: HandlerContext,
        event: EventEnvelope,
    ) -> Result<HandlerResult, HandlerError> {
        let action = if let Some(action_id) = event
            .payload
            .get("action_id")
            .and_then(|v| v.as_str())
            .and_then(|v| Uuid::parse_str(v).ok())
        {
            let Some(action) = self
                .services
                .repo
                .get_automation_action(action_id)
                .await
                .map_err(|e| HandlerError::Transient(e.to_string()))?
            else {
                return Ok(HandlerResult::Skipped(format!(
                    "action {action_id} not found"
                )));
            };
            if action.status != "scheduled" {
                return Ok(HandlerResult::Skipped(format!(
                    "action {action_id} status {} is not scheduled",
                    action.status
                )));
            }
            sqlx::query(
                "UPDATE chain_automation_actions SET status='submitted', updated_at=NOW() WHERE id=$1 AND status='scheduled'",
            )
            .bind(action_id)
            .execute(self.services.repo.pool())
            .await
            .map_err(|e| HandlerError::Transient(e.to_string()))?;
            action
        } else {
            let Some(action) = self
                .services
                .repo
                .lock_next_automation_action()
                .await
                .map_err(|e| HandlerError::Transient(e.to_string()))?
            else {
                return Ok(HandlerResult::Skipped(
                    "no scheduled automation action ready".to_string(),
                ));
            };
            action
        };

        let anchor_payload = json!({
            "action_id": action.id,
            "action_type": action.action_type,
            "target_type": action.target_type,
            "target_id": action.target_id,
            "action_uid_hash": action.target_uid_hash,
            "payload_hash": action.payload_hash,
            "executable_after": action.executable_after,
            "expires_at": action.expires_at,
            "payload": action.payload,
            "contract_method": "scheduleAction",
            "automation_stage": "schedule",
        });

        let subject_uid_hash = self.services.subject_hash_service.hash_uuid(
            ChainHashDomain::Audit,
            "automation_action",
            action.id,
        );
        let anchor_payload_hash = self
            .services
            .payload_hash_service
            .payload_hash(
                ChainHashDomain::Audit,
                "automation_action_anchor",
                &anchor_payload,
            )
            .map_err(|e| HandlerError::Transient(e.to_string()))?;

        let anchor_id = self
            .services
            .repo
            .create_anchor(&CreateAnchorInput {
                network_id: action.network_id,
                anchor_type: "automation_action".to_string(),
                subject_type: "chain_automation_action".to_string(),
                subject_id: action.id,
                subject_uid_hash,
                payload_hash: anchor_payload_hash,
                merkle_root: None,
                manifest_hash: None,
                contract_key: "contract_automation_executor".to_string(),
                contract_address: self
                    .services
                    .chain_contracts
                    .contract_automation_executor
                    .clone(),
                contract_method: "scheduleAction".to_string(),
                idempotency_key: format!("anchor:automation_action:{}", action.id),
            })
            .await
            .map_err(|e| HandlerError::Transient(e.to_string()))?;

        self.services
            .cache_contract_address(
                self.services.default_network.chain_id,
                "contract_automation_executor",
                &self.services.chain_contracts.contract_automation_executor,
            )
            .await?;

        let job_id = self
            .services
            .repo
            .create_anchor_job(&CreateAnchorJobInput {
                anchor_id: Some(anchor_id),
                network_id: action.network_id,
                job_type: "execute_automation_action".to_string(),
                priority: 40,
                payload: json!({
                    "action_id": action.id,
                    "anchor_id": anchor_id,
                    "job_stage": "schedule",
                    "contract_address": self.services.chain_contracts.contract_automation_executor,
                    "contract_method": "scheduleAction",
                    "action_type": action.action_type,
                    "target_uid_hash": action.target_uid_hash,
                    "payload_hash": action.payload_hash,
                    "executable_after": action.executable_after,
                    "expires_at": action.expires_at,
                    "payload": action.payload,
                }),
                idempotency_key: format!("job:execute_automation_action:schedule:{}", action.id),
                scheduled_at: OffsetDateTime::now_utc(),
                max_attempts: self.services.chain_anchor.retry.max_attempts as i32,
            })
            .await
            .map_err(|e| HandlerError::Transient(e.to_string()))?;

        self.services
            .emit_chain_outbox(
                "chain.anchor.job_created.v1",
                "chain_anchor_job",
                Some(job_id),
                json!({
                    "job_id": job_id,
                    "anchor_id": anchor_id,
                    "job_type": "execute_automation_action",
                    "action_id": action.id,
                }),
            )
            .await?;

        ChainHandlerServices::ok(json!({
            "action_id": action.id,
            "anchor_id": anchor_id,
            "job_id": job_id,
            "status": "submitted",
        }))
    }
}

fn map_action_type(
    event_type: &str,
    anchor: &infra_chain_postgres::ChainAnchorRow,
) -> Option<&'static str> {
    match event_type {
        "chain.anchor.confirmed.v1" if anchor.subject_type == "license" => Some("expire_license"),
        "chain.anchor.confirmed.v1" if anchor.subject_type == "access_grant" => {
            Some("exhaust_grant")
        }
        "chain.anchor.failed.v1" if anchor.subject_type == "asset" => Some("suspend_asset_grants"),
        "chain.anchor.failed.v1" if anchor.subject_type == "license" => {
            Some("revoke_disputed_license")
        }
        "chain.anchor.confirmed.v1" if anchor.anchor_type == "api_usage_batch" => {
            Some("anchor_usage_batch")
        }
        "chain.anchor.confirmed.v1" if anchor.anchor_type == "download_usage_batch" => {
            Some("anchor_usage_batch")
        }
        "chain.anchor.confirmed.v1" if anchor.anchor_type == "order_payment" => {
            Some("anchor_usage_batch")
        }
        "chain.anchor.confirmed.v1" if anchor.anchor_type == "audit_batch" => {
            Some("anchor_audit_batch")
        }
        "chain.anchor.confirmed.v1" if anchor.anchor_type == "license" => {
            Some("anchor_audit_batch")
        }
        _ => None,
    }
}
