use std::time::Duration;

use alloy::primitives::keccak256;
use app_worker::{EventHandler, HandlerContext, HandlerError, HandlerResult};
use async_trait::async_trait;
use domain_events::EventEnvelope;
use infra_chain_merkle::ChainHashDomain;
use infra_chain_postgres::{
    CreateAnchorInput, CreateAnchorJobInput, CreateMerkleBatchInput, CreateMerkleLeafInput,
};
use serde_json::json;
use time::{Duration as TimeDuration, OffsetDateTime};

use super::ChainHandlerServices;

#[derive(Clone)]
pub struct MerkleBatchBuilderHandler {
    services: ChainHandlerServices,
}

impl MerkleBatchBuilderHandler {
    pub fn new(services: ChainHandlerServices) -> Self {
        Self { services }
    }
}

#[async_trait]
impl EventHandler for MerkleBatchBuilderHandler {
    fn name(&self) -> &'static str {
        "chain-merkle-batch-builder"
    }

    fn interested_subjects(&self) -> &'static [&'static str] {
        &[
            "hermes.*.usage.recorded.v1",
            "hermes.*.audit.log.created.v1",
        ]
    }

    async fn handle(
        &self,
        _ctx: HandlerContext,
        event: EventEnvelope,
    ) -> Result<HandlerResult, HandlerError> {
        let (batch_type, anchor_type, job_type, domain) = match event.event_type.as_str() {
            "usage.recorded.v1" => (
                "api_usage",
                "api_usage_batch",
                "anchor_usage_batch",
                ChainHashDomain::Usage,
            ),
            "audit.log.created.v1" => (
                "audit_log",
                "audit_batch",
                "anchor_audit_batch",
                ChainHashDomain::Audit,
            ),
            _ => {
                return Ok(HandlerResult::Skipped(format!(
                    "unsupported event_type {}",
                    event.event_type
                )));
            }
        };

        let now = OffsetDateTime::now_utc();
        let period_start = now
            .replace_minute(0)
            .map_err(|e| HandlerError::Transient(e.to_string()))?
            .replace_second(0)
            .map_err(|e| HandlerError::Transient(e.to_string()))?
            .replace_millisecond(0)
            .map_err(|e| HandlerError::Transient(e.to_string()))?;
        let period_end = period_start + TimeDuration::hours(1);
        let period_start_s = period_start.unix_timestamp().to_string();
        let period_end_s = period_end.unix_timestamp().to_string();

        let lock_key =
            self.services
                .redis_key_merkle_batch_lock(batch_type, &period_start_s, &period_end_s);
        let acquired = self
            .services
            .redis_lock(
                &lock_key,
                &event.event_id.to_string(),
                Duration::from_secs(30),
            )
            .await?;
        if !acquired {
            return Ok(HandlerResult::Skipped(format!(
                "merkle batch lock exists for {batch_type}"
            )));
        }

        let result = async {
            let network_id = self.services.ensure_network_id().await?;
            let payload = ChainHandlerServices::scrub_sensitive_payload(&event.payload);
            let canonical_payload = payload.clone();
            let leaf_hash = format!(
                "0x{}",
                hex::encode(keccak256(
                    serde_json::to_vec(&canonical_payload)
                        .map_err(|e| HandlerError::Transient(e.to_string()))?
                ))
            );
            let source_filter = json!({
                "event_type": event.event_type,
                "period_start": period_start,
                "period_end": period_end,
            });
            let source_filter_hash = format!(
                "0x{}",
                hex::encode(keccak256(
                    serde_json::to_vec(&source_filter)
                        .map_err(|e| HandlerError::Transient(e.to_string()))?
                ))
            );

            let batch_id = self
                .services
                .repo
                .create_merkle_batch(&CreateMerkleBatchInput {
                    network_id,
                    batch_type: batch_type.to_string(),
                    period_start,
                    period_end,
                    source_table: if batch_type == "api_usage" {
                        "usage_events".to_string()
                    } else {
                        "audit_logs".to_string()
                    },
                    source_filter,
                    source_filter_hash,
                    leaf_count: 1,
                    merkle_root: leaf_hash.clone(),
                    manifest_hash: leaf_hash.clone(),
                })
                .await
                .map_err(|e| HandlerError::Transient(e.to_string()))?;

            self.services
                .repo
                .insert_merkle_leaf(&CreateMerkleLeafInput {
                    batch_id,
                    leaf_index: 0,
                    leaf_hash: leaf_hash.clone(),
                    source_table: if batch_type == "api_usage" {
                        "usage_events".to_string()
                    } else {
                        "audit_logs".to_string()
                    },
                    source_id: event.event_id,
                    source_event_id: Some(event.event_id.to_string()),
                    canonical_payload,
                    proof: json!([]),
                })
                .await
                .map_err(|e| HandlerError::Transient(e.to_string()))?;

            let subject_uid_hash =
                self.services
                    .subject_hash_service
                    .hash_uuid(domain, "merkle_batch", batch_id);
            let payload_hash = self
                .services
                .payload_hash_service
                .payload_hash(
                    domain,
                    "merkle_batch",
                    &json!({
                        "batch_id": batch_id,
                        "merkle_root": leaf_hash,
                    }),
                )
                .map_err(|e| HandlerError::Transient(e.to_string()))?;

            let anchor_id = self
                .services
                .repo
                .create_anchor(&CreateAnchorInput {
                    network_id,
                    anchor_type: anchor_type.to_string(),
                    subject_type: "merkle_batch".to_string(),
                    subject_id: batch_id,
                    subject_uid_hash,
                    payload_hash,
                    merkle_root: Some(leaf_hash.clone()),
                    manifest_hash: Some(leaf_hash.clone()),
                    contract_key: "usage_merkle_anchor".to_string(),
                    contract_address: self.services.chain_contracts.usage_merkle_anchor.clone(),
                    contract_method: "anchorUsageBatch".to_string(),
                    idempotency_key: format!("anchor:{}:{}", anchor_type, batch_id),
                })
                .await
                .map_err(|e| HandlerError::Transient(e.to_string()))?;

            let job_id = self
                .services
                .repo
                .create_anchor_job(&CreateAnchorJobInput {
                    anchor_id: Some(anchor_id),
                    network_id,
                    job_type: job_type.to_string(),
                    priority: 50,
                    payload: json!({
                        "batch_id": batch_id,
                        "anchor_id": anchor_id,
                        "contract_address": self.services.chain_contracts.usage_merkle_anchor,
                        "contract_method": "anchorUsageBatch",
                        "batch_type": batch_type,
                    }),
                    idempotency_key: format!("job:{}:{}", job_type, batch_id),
                    scheduled_at: OffsetDateTime::now_utc(),
                    max_attempts: self.services.chain_anchor.retry.max_attempts as i32,
                })
                .await
                .map_err(|e| HandlerError::Transient(e.to_string()))?;

            self.services
                .emit_chain_outbox(
                    "chain.merkle_batch.created.v1",
                    "chain_merkle_batch",
                    Some(batch_id),
                    json!({
                        "batch_id": batch_id,
                        "anchor_id": anchor_id,
                        "job_id": job_id,
                        "batch_type": batch_type,
                        "period_start": period_start,
                        "period_end": period_end,
                    }),
                )
                .await?;

            self.services
                .emit_chain_outbox(
                    "chain.anchor.job_created.v1",
                    "chain_anchor_job",
                    Some(job_id),
                    json!({
                        "job_id": job_id,
                        "anchor_id": anchor_id,
                        "job_type": job_type,
                    }),
                )
                .await?;

            ChainHandlerServices::ok(json!({
                "batch_id": batch_id,
                "anchor_id": anchor_id,
                "job_id": job_id,
                "batch_type": batch_type,
            }))
        }
        .await;

        self.services.redis_unlock(&lock_key).await;
        result
    }
}
