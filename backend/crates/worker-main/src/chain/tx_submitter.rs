use std::time::Duration;

use alloy::primitives::keccak256;
use app_worker::{EventHandler, HandlerContext, HandlerError, HandlerResult};
use async_trait::async_trait;
use domain_events::EventEnvelope;
use infra_chain_postgres::{ChainAnchorJobStatus, CreateTransactionInput};
use serde_json::json;
use uuid::Uuid;

use super::ChainHandlerServices;

#[derive(Clone)]
pub struct ChainTransactionSubmitterHandler {
    services: ChainHandlerServices,
}

impl ChainTransactionSubmitterHandler {
    pub fn new(services: ChainHandlerServices) -> Self {
        Self { services }
    }
}

#[async_trait]
impl EventHandler for ChainTransactionSubmitterHandler {
    fn name(&self) -> &'static str {
        "chain-transaction-submitter"
    }

    fn interested_subjects(&self) -> &'static [&'static str] {
        &["hermes.*.chain.anchor.job_created.v1"]
    }

    async fn handle(
        &self,
        _ctx: HandlerContext,
        event: EventEnvelope,
    ) -> Result<HandlerResult, HandlerError> {
        let job_id = event
            .payload
            .get("job_id")
            .and_then(|v| v.as_str())
            .and_then(|v| Uuid::parse_str(v).ok())
            .ok_or_else(|| HandlerError::InvalidPayload("missing job_id".to_string()))?;

        let lock_key = self.services.redis_key_tx_submit(job_id);
        let acquired = self
            .services
            .redis_lock(
                &lock_key,
                &event.event_id.to_string(),
                Duration::from_secs(120),
            )
            .await?;
        if !acquired {
            return Ok(HandlerResult::Skipped(format!(
                "tx submit lock already exists for job {job_id}"
            )));
        }

        let result = async {
            let nonce_lock_key = self.services.redis_key_nonce_lock(
                self.services.default_network.chain_id,
                &self.services.chain_anchor.wallets.anchor.address,
            );
            let nonce_lock_acquired = self
                .services
                .redis_lock(
                    &nonce_lock_key,
                    &event.event_id.to_string(),
                    Duration::from_secs(30),
                )
                .await?;
            if !nonce_lock_acquired {
                return Ok(HandlerResult::Skipped(
                    "nonce lock already held by another worker".to_string(),
                ));
            }

            let Some(job) = self
                .services
                .repo
                .get_job(job_id)
                .await
                .map_err(|e| HandlerError::Transient(e.to_string()))?
            else {
                return Ok(HandlerResult::Skipped(format!("job {job_id} not found")));
            };

            if !matches!(job.status.as_str(), "pending" | "retrying" | "locked") {
                return Ok(HandlerResult::Skipped(format!(
                    "job {job_id} status {} not submit-ready",
                    job.status
                )));
            }

            let to_address = job
                .payload
                .get("contract_address")
                .and_then(|v| v.as_str())
                .ok_or_else(|| {
                    HandlerError::InvalidPayload("missing contract_address".to_string())
                })?
                .to_string();
            let method_name = job
                .payload
                .get("contract_method")
                .and_then(|v| v.as_str())
                .unwrap_or("unknown_method")
                .to_string();

            let tx_hash = format!(
                "0x{}",
                hex::encode(keccak256(
                    format!("{}:{}", job.id, event.event_id).as_bytes()
                ))
            );

            let tx_create_result = self
                .services
                .repo
                .create_transaction(&CreateTransactionInput {
                    network_id: job.network_id,
                    anchor_id: job.anchor_id,
                    job_id: Some(job.id),
                    from_address: self.services.chain_anchor.wallets.anchor.address.clone(),
                    to_address,
                    nonce: i64::from(job.attempts.max(0)),
                    tx_hash: tx_hash.clone(),
                    method_name,
                    calldata_hash: format!(
                        "0x{}",
                        hex::encode(keccak256(job.payload.to_string().as_bytes()))
                    ),
                    value_wei: "0".to_string(),
                })
                .await
                .map_err(|e| HandlerError::Transient(e.to_string()));
            self.services.redis_unlock(&nonce_lock_key).await;
            tx_create_result?;

            self.services
                .repo
                .mark_transaction_submitted(&tx_hash)
                .await
                .map_err(|e| HandlerError::Transient(e.to_string()))?;

            if let Some(anchor_id) = job.anchor_id {
                self.services
                    .repo
                    .mark_anchor_submitted(anchor_id, &tx_hash)
                    .await
                    .map_err(|e| HandlerError::Transient(e.to_string()))?;
            }

            self.services
                .repo
                .mark_job_status(job.id, ChainAnchorJobStatus::Submitted, None, None)
                .await
                .map_err(|e| HandlerError::Transient(e.to_string()))?;

            self.services
                .emit_chain_outbox(
                    "chain.tx.submitted.v1",
                    "chain_transaction",
                    Some(job.id),
                    json!({
                        "job_id": job.id,
                        "anchor_id": job.anchor_id,
                        "tx_hash": tx_hash,
                    }),
                )
                .await?;

            ChainHandlerServices::ok(json!({
                "job_id": job.id,
                "tx_hash": tx_hash,
                "status": "submitted",
            }))
        }
        .await;

        self.services.redis_unlock(&lock_key).await;
        result
    }
}
