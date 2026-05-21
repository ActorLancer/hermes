use std::time::Duration;

use alloy::primitives::{Address, U256};
use app_worker::{EventHandler, HandlerContext, HandlerError, HandlerResult};
use async_trait::async_trait;
use domain_events::EventEnvelope;
use infra_chain_postgres::{ChainAnchorJobStatus, CreateTransactionInput};
use serde_json::json;
use uuid::Uuid;

use super::{ChainHandlerServices, calldata::build_job_call};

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
        &[
            "hermes.*.chain.anchor.job_created.v1",
            "hermes.*.chain.anchor.requested.v1",
        ]
    }

    async fn handle(
        &self,
        _ctx: HandlerContext,
        event: EventEnvelope,
    ) -> Result<HandlerResult, HandlerError> {
        let requested_job_id = event
            .payload
            .get("job_id")
            .and_then(|v| v.as_str())
            .and_then(|v| Uuid::parse_str(v).ok());

        let job_id_for_lock = requested_job_id.unwrap_or(event.event_id);
        let lock_key = self.services.redis_key_tx_submit(job_id_for_lock);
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
                "tx submit lock already exists for job {job_id_for_lock}"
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

            let job = if let Some(job_id) = requested_job_id {
                let Some(job) = self
                    .services
                    .repo
                    .get_job(job_id)
                    .await
                    .map_err(|e| HandlerError::Transient(e.to_string()))?
                else {
                    return Ok(HandlerResult::Skipped(format!("job {job_id} not found")));
                };
                job
            } else {
                let worker_id = format!(
                    "{}-{}",
                    self.services.chain_anchor.worker_id_prefix, event.event_id
                );
                let Some(job) = self
                    .services
                    .repo
                    .lock_next_job(
                        &worker_id,
                        self.services.chain_anchor.job_lock_seconds as i64,
                    )
                    .await
                    .map_err(|e| HandlerError::Transient(e.to_string()))?
                else {
                    return Ok(HandlerResult::Skipped(
                        "no ready chain job found".to_string(),
                    ));
                };
                job
            };

            if !matches!(job.status.as_str(), "pending" | "retrying" | "locked") {
                return Ok(HandlerResult::Skipped(format!(
                    "job {} status {} not submit-ready",
                    job.id, job.status
                )));
            }

            let from = self
                .services
                .chain_anchor
                .wallets
                .anchor
                .address
                .parse::<Address>()
                .map_err(|e| {
                    HandlerError::InvalidPayload(format!("invalid anchor wallet address: {e}"))
                })?;
            let nonce = self
                .services
                .evm
                .get_transaction_count(from)
                .await
                .map_err(|e| HandlerError::Transient(e.to_string()))?;
            let call = build_job_call(&self.services, &job)?;
            let submission = self
                .services
                .evm
                .submit_write(&infra_chain_evm::EvmWriteRequest {
                    from,
                    to: call.to,
                    data: call.data.clone(),
                    value_wei: U256::ZERO,
                    nonce: Some(nonce),
                })
                .await
                .map_err(|e| HandlerError::Transient(e.to_string()))?;
            let tx_hash = submission.tx_hash;

            let tx_create_result = self
                .services
                .repo
                .create_transaction(&CreateTransactionInput {
                    network_id: job.network_id,
                    anchor_id: job.anchor_id,
                    job_id: Some(job.id),
                    from_address: self.services.chain_anchor.wallets.anchor.address.clone(),
                    to_address: format!("{:#x}", call.to),
                    nonce: nonce as i64,
                    tx_hash: tx_hash.clone(),
                    method_name: call.method_name.clone(),
                    calldata_hash: format!(
                        "0x{}",
                        hex::encode(alloy::primitives::keccak256(call.data.as_ref()))
                    ),
                    value_wei: "0".to_string(),
                })
                .await
                .map_err(|e| HandlerError::Transient(e.to_string()));
            self.services.redis_unlock(&nonce_lock_key).await;
            let transaction_id = tx_create_result?;

            self.services
                .repo
                .create_transaction_attempt(transaction_id, &tx_hash)
                .await
                .map_err(|e| HandlerError::Transient(e.to_string()))?;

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
            if let Some(license_id) = call.license_id
                && let Some(proof) = self
                    .services
                    .repo
                    .get_latest_license_proof(license_id)
                    .await
                    .map_err(|e| HandlerError::Transient(e.to_string()))?
            {
                let contract_address = format!("{:#x}", call.to);
                self.services
                    .repo
                    .mark_proof_submitted(
                        proof.id,
                        self.services.default_network.chain_id as i64,
                        &contract_address,
                        &tx_hash,
                    )
                    .await
                    .map_err(|e| HandlerError::Transient(e.to_string()))?;
                self.services
                    .emit_chain_outbox(
                        "license.chain_submitted.v1",
                        "license",
                        Some(license_id),
                        json!({
                            "license_id": license_id,
                            "proof_id": proof.id,
                            "anchor_id": job.anchor_id,
                            "job_id": job.id,
                            "tx_hash": tx_hash,
                            "chain_status": "submitted",
                        }),
                    )
                    .await?;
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
