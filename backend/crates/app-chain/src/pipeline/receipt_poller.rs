use app_worker::{EventHandler, HandlerContext, HandlerError, HandlerResult};
use async_trait::async_trait;
use domain_events::EventEnvelope;
use infra_chain_merkle::ChainHashDomain;
use infra_chain_postgres::{ChainAnchorJobStatus, CreateAnchorInput, CreateAnchorJobInput};
use serde_json::{Value, json};
use uuid::Uuid;

use super::ChainHandlerServices;

#[derive(Clone)]
pub struct ChainReceiptPollerHandler {
    services: ChainHandlerServices,
}

impl ChainReceiptPollerHandler {
    pub fn new(services: ChainHandlerServices) -> Self {
        Self { services }
    }

    async fn process_tx_hash(&self, tx_hash: &str) -> Result<Option<Value>, HandlerError> {
        let receipt = self
            .services
            .evm
            .get_transaction_receipt(tx_hash)
            .await
            .map_err(|e| HandlerError::Transient(e.to_string()))?;

        let Some(receipt) = receipt else {
            if let Some(tx) = self
                .services
                .repo
                .get_transaction_by_hash(tx_hash)
                .await
                .map_err(|e| HandlerError::Transient(e.to_string()))?
                && tx.status == "confirmed"
            {
                self.handle_confirmed_tx_reorg(
                    tx_hash,
                    tx.anchor_id,
                    tx.job_id,
                    "receipt_missing_after_confirmation",
                )
                .await?;
                return Ok(Some(json!({
                    "tx_hash": tx_hash,
                    "status": "reorged",
                    "reason": "receipt_missing_after_confirmation",
                })));
            }
            return Ok(None);
        };

        let Some(tx) = self
            .services
            .repo
            .get_transaction_by_hash(tx_hash)
            .await
            .map_err(|e| HandlerError::Transient(e.to_string()))?
        else {
            return Ok(Some(json!({
                "tx_hash": tx_hash,
                "status": "missing",
            })));
        };

        if receipt_status_success(&receipt) {
            let block_number = receipt
                .get("blockNumber")
                .and_then(|v| v.as_str())
                .and_then(hex_to_i64)
                .unwrap_or_default();
            let block_hash = receipt
                .get("blockHash")
                .and_then(|v| v.as_str())
                .map(str::to_string);

            self.services
                .repo
                .mark_transaction_confirmed(tx_hash, block_number, block_hash.as_deref(), &receipt)
                .await
                .map_err(|e| HandlerError::Transient(e.to_string()))?;
            self.services
                .repo
                .mark_transaction_attempt_confirmed(tx_hash)
                .await
                .map_err(|e| HandlerError::Transient(e.to_string()))?;

            if let Some(anchor_id) = tx.anchor_id {
                self.services
                    .repo
                    .mark_anchor_confirmed(
                        anchor_id,
                        tx_hash,
                        block_number,
                        block_hash.as_deref(),
                        None,
                        self.services.chain_anchor.finality_confirmations as i32,
                    )
                    .await
                    .map_err(|e| HandlerError::Transient(e.to_string()))?;

                if let Some(anchor) = self
                    .services
                    .repo
                    .get_anchor(anchor_id)
                    .await
                    .map_err(|e| HandlerError::Transient(e.to_string()))?
                {
                    if anchor.subject_type == "license"
                        && let Some(proof) = self
                            .services
                            .repo
                            .get_latest_license_proof(anchor.subject_id)
                            .await
                            .map_err(|e| HandlerError::Transient(e.to_string()))?
                    {
                        self.services
                            .repo
                            .mark_proof_confirmed(
                                proof.id,
                                block_number,
                                block_hash.as_deref(),
                                self.services.chain_anchor.finality_confirmations as i32,
                            )
                            .await
                            .map_err(|e| HandlerError::Transient(e.to_string()))?;
                        self.services
                            .emit_chain_outbox(
                                "license.chain_synced.v1",
                                "license",
                                Some(anchor.subject_id),
                                json!({
                                    "license_id": anchor.subject_id,
                                    "proof_id": proof.id,
                                    "anchor_id": anchor_id,
                                    "tx_hash": tx_hash,
                                    "block_number": block_number,
                                    "chain_status": "confirmed",
                                }),
                            )
                            .await?;
                    }

                    if matches!(
                        anchor.anchor_type.as_str(),
                        "api_usage_batch"
                            | "download_usage_batch"
                            | "order_payment"
                            | "audit_batch"
                    ) {
                        self.services
                            .repo
                            .mark_merkle_batch_anchored_by_anchor(anchor_id)
                            .await
                            .map_err(|e| HandlerError::Transient(e.to_string()))?;
                        self.services
                            .emit_chain_outbox(
                                "chain.merkle_batch.anchored.v1",
                                "chain_merkle_batch",
                                Some(anchor.subject_id),
                                json!({
                                    "batch_id": anchor.subject_id,
                                    "anchor_id": anchor_id,
                                    "anchor_type": anchor.anchor_type,
                                    "tx_hash": tx_hash,
                                    "block_number": block_number,
                                }),
                            )
                            .await?;
                    }

                    if anchor.subject_type == "chain_automation_action" {
                        if anchor.contract_method == "scheduleAction" {
                            if let Some(action) = self
                                .services
                                .repo
                                .get_automation_action(anchor.subject_id)
                                .await
                                .map_err(|e| HandlerError::Transient(e.to_string()))?
                            {
                                let payload = json!({
                                    "action_id": action.id,
                                    "anchor_id": anchor.id,
                                    "job_stage": "execute",
                                    "contract_address": self.services.chain_contracts.contract_automation_executor,
                                    "contract_method": "executeAction",
                                    "action_type": action.action_type,
                                    "target_uid_hash": action.target_uid_hash,
                                    "payload_hash": action.payload_hash,
                                    "payload": action.payload,
                                });
                                let payload_hash = self
                                    .services
                                    .payload_hash_service
                                    .payload_hash(
                                        ChainHashDomain::Audit,
                                        "automation_action_execute",
                                        &payload,
                                    )
                                    .map_err(|e| HandlerError::Transient(e.to_string()))?;
                                let subject_uid_hash =
                                    self.services.subject_hash_service.hash_uuid(
                                        ChainHashDomain::Audit,
                                        "automation_action",
                                        action.id,
                                    );
                                let execute_anchor_id = self
                                    .services
                                    .repo
                                    .create_anchor(&CreateAnchorInput {
                                        network_id: anchor.network_id,
                                        anchor_type: "automation_action".to_string(),
                                        subject_type: "chain_automation_action".to_string(),
                                        subject_id: action.id,
                                        subject_uid_hash,
                                        payload_hash,
                                        merkle_root: None,
                                        manifest_hash: None,
                                        contract_key: "contract_automation_executor".to_string(),
                                        contract_address: self
                                            .services
                                            .chain_contracts
                                            .contract_automation_executor
                                            .clone(),
                                        contract_method: "executeAction".to_string(),
                                        idempotency_key: format!(
                                            "anchor:automation_action:execute:{}",
                                            action.id
                                        ),
                                    })
                                    .await
                                    .map_err(|e| HandlerError::Transient(e.to_string()))?;
                                let execute_job_id = self
                                    .services
                                    .repo
                                    .create_anchor_job(&CreateAnchorJobInput {
                                        anchor_id: Some(execute_anchor_id),
                                        network_id: anchor.network_id,
                                        job_type: "execute_automation_action".to_string(),
                                        priority: 35,
                                        payload,
                                        idempotency_key: format!(
                                            "job:execute_automation_action:execute:{}",
                                            action.id
                                        ),
                                        scheduled_at: time::OffsetDateTime::now_utc(),
                                        max_attempts: self.services.chain_anchor.retry.max_attempts
                                            as i32,
                                    })
                                    .await
                                    .map_err(|e| HandlerError::Transient(e.to_string()))?;
                                self.services
                                    .emit_chain_outbox(
                                        "chain.anchor.job_created.v1",
                                        "chain_anchor_job",
                                        Some(execute_job_id),
                                        json!({
                                            "job_id": execute_job_id,
                                            "anchor_id": execute_anchor_id,
                                            "job_type": "execute_automation_action",
                                            "action_id": action.id,
                                        }),
                                    )
                                    .await?;
                            }
                        } else if anchor.contract_method == "executeAction" {
                            self.services
                                .repo
                                .mark_automation_action_executed(anchor.subject_id, tx_hash)
                                .await
                                .map_err(|e| HandlerError::Transient(e.to_string()))?;
                            self.services
                                .emit_chain_outbox(
                                    "chain.automation.executed.v1",
                                    "chain_automation_action",
                                    Some(anchor.subject_id),
                                    json!({
                                        "action_id": anchor.subject_id,
                                        "anchor_id": anchor_id,
                                        "tx_hash": tx_hash,
                                        "block_number": block_number,
                                    }),
                                )
                                .await?;
                        }
                    }
                }
            }

            if let Some(job_id) = tx.job_id {
                self.services
                    .repo
                    .mark_job_status(job_id, ChainAnchorJobStatus::Confirmed, None, None)
                    .await
                    .map_err(|e| HandlerError::Transient(e.to_string()))?;
            }

            self.services
                .emit_chain_outbox(
                    "chain.tx.confirmed.v1",
                    "chain_transaction",
                    Some(tx.id),
                    json!({
                        "tx_hash": tx_hash,
                        "transaction_id": tx.id,
                        "anchor_id": tx.anchor_id,
                        "job_id": tx.job_id,
                        "block_number": block_number,
                        "block_hash": block_hash,
                    }),
                )
                .await?;

            if let Some(anchor_id) = tx.anchor_id {
                self.services
                    .emit_chain_outbox(
                        "chain.anchor.confirmed.v1",
                        "chain_anchor",
                        Some(anchor_id),
                        json!({
                            "anchor_id": anchor_id,
                            "tx_hash": tx_hash,
                            "block_number": block_number,
                        }),
                    )
                    .await?;
            }

            return Ok(Some(json!({
                "tx_hash": tx_hash,
                "status": "confirmed",
                "block_number": block_number,
            })));
        }

        let fail_reason = extract_revert_reason(&receipt)
            .unwrap_or_else(|| "transaction reverted on chain".to_string());
        self.services
            .repo
            .mark_transaction_failed(tx_hash, &fail_reason)
            .await
            .map_err(|e| HandlerError::Transient(e.to_string()))?;
        self.services
            .repo
            .mark_transaction_attempt_failed(tx_hash, &fail_reason)
            .await
            .map_err(|e| HandlerError::Transient(e.to_string()))?;

        if let Some(anchor_id) = tx.anchor_id {
            self.services
                .repo
                .mark_anchor_failed(anchor_id, "reverted", &fail_reason)
                .await
                .map_err(|e| HandlerError::Transient(e.to_string()))?;
            if let Some(anchor) = self
                .services
                .repo
                .get_anchor(anchor_id)
                .await
                .map_err(|e| HandlerError::Transient(e.to_string()))?
            {
                if anchor.subject_type == "license"
                    && let Some(proof) = self
                        .services
                        .repo
                        .get_latest_license_proof(anchor.subject_id)
                        .await
                        .map_err(|e| HandlerError::Transient(e.to_string()))?
                {
                    self.services
                        .repo
                        .mark_proof_failed(proof.id, "reverted", &fail_reason)
                        .await
                        .map_err(|e| HandlerError::Transient(e.to_string()))?;
                    self.services
                        .emit_chain_outbox(
                            "license.chain_failed.v1",
                            "license",
                            Some(anchor.subject_id),
                            json!({
                                "license_id": anchor.subject_id,
                                "proof_id": proof.id,
                                "anchor_id": anchor_id,
                                "tx_hash": tx_hash,
                                "error_code": "reverted",
                                "reason": fail_reason,
                                "chain_status": "failed",
                            }),
                        )
                        .await?;
                }

                if matches!(
                    anchor.anchor_type.as_str(),
                    "api_usage_batch" | "download_usage_batch" | "order_payment" | "audit_batch"
                ) {
                    self.services
                        .repo
                        .mark_merkle_batch_failed_by_anchor(anchor_id)
                        .await
                        .map_err(|e| HandlerError::Transient(e.to_string()))?;
                    self.services
                        .emit_chain_outbox(
                            "chain.merkle_batch.failed.v1",
                            "chain_merkle_batch",
                            Some(anchor.subject_id),
                            json!({
                                "batch_id": anchor.subject_id,
                                "anchor_id": anchor_id,
                                "anchor_type": anchor.anchor_type,
                                "tx_hash": tx_hash,
                                "error_code": "reverted",
                                "reason": fail_reason,
                            }),
                        )
                        .await?;
                }

                if anchor.subject_type == "chain_automation_action" {
                    self.services
                        .repo
                        .mark_automation_action_failed(anchor.subject_id, Some(tx_hash))
                        .await
                        .map_err(|e| HandlerError::Transient(e.to_string()))?;
                    self.services
                        .emit_chain_outbox(
                            "chain.automation.failed.v1",
                            "chain_automation_action",
                            Some(anchor.subject_id),
                            json!({
                                "action_id": anchor.subject_id,
                                "anchor_id": anchor_id,
                                "tx_hash": tx_hash,
                                "error_code": "reverted",
                                "reason": fail_reason,
                            }),
                        )
                        .await?;
                }
            }

            self.services
                .emit_chain_outbox(
                    "chain.anchor.failed.v1",
                    "chain_anchor",
                    Some(anchor_id),
                    json!({
                        "anchor_id": anchor_id,
                        "tx_hash": tx_hash,
                        "error_code": "reverted",
                        "reason": fail_reason,
                    }),
                )
                .await?;
        }

        if let Some(job_id) = tx.job_id {
            let status = if should_mark_dead(tx.job_id, tx_hash, &self.services).await? {
                ChainAnchorJobStatus::Dead
            } else {
                ChainAnchorJobStatus::Retrying
            };
            let next_retry = if matches!(status, ChainAnchorJobStatus::Dead) {
                None
            } else {
                Some(self.services.chain_anchor.retry.initial_backoff_seconds as i64)
            };
            self.services
                .repo
                .mark_job_status(job_id, status, Some(&fail_reason), next_retry)
                .await
                .map_err(|e| HandlerError::Transient(e.to_string()))?;
        }

        self.services
            .emit_chain_outbox(
                "chain.tx.failed.v1",
                "chain_transaction",
                Some(tx.id),
                json!({
                    "tx_hash": tx_hash,
                    "transaction_id": tx.id,
                    "anchor_id": tx.anchor_id,
                    "job_id": tx.job_id,
                    "error_code": "reverted",
                    "reason": fail_reason,
                }),
            )
            .await?;

        Ok(Some(json!({
            "tx_hash": tx_hash,
            "status": "failed",
        })))
    }

    async fn handle_confirmed_tx_reorg(
        &self,
        tx_hash: &str,
        anchor_id: Option<Uuid>,
        job_id: Option<Uuid>,
        reason: &str,
    ) -> Result<(), HandlerError> {
        self.services
            .repo
            .mark_transaction_failed(tx_hash, reason)
            .await
            .map_err(|e| HandlerError::Transient(e.to_string()))?;
        self.services
            .repo
            .mark_transaction_attempt_failed(tx_hash, reason)
            .await
            .map_err(|e| HandlerError::Transient(e.to_string()))?;

        if let Some(anchor_id) = anchor_id {
            self.services
                .repo
                .mark_anchor_failed(anchor_id, "reorged", reason)
                .await
                .map_err(|e| HandlerError::Transient(e.to_string()))?;

            if let Some(anchor) = self
                .services
                .repo
                .get_anchor(anchor_id)
                .await
                .map_err(|e| HandlerError::Transient(e.to_string()))?
                && anchor.subject_type == "license"
                && let Some(proof) = self
                    .services
                    .repo
                    .get_latest_license_proof(anchor.subject_id)
                    .await
                    .map_err(|e| HandlerError::Transient(e.to_string()))?
            {
                self.services
                    .repo
                    .mark_proof_reorged(proof.id, "chain_reorg", Some(reason))
                    .await
                    .map_err(|e| HandlerError::Transient(e.to_string()))?;
                self.services
                    .emit_chain_outbox(
                        "license.chain_reorged.v1",
                        "license",
                        Some(anchor.subject_id),
                        json!({
                            "license_id": anchor.subject_id,
                            "proof_id": proof.id,
                            "anchor_id": anchor_id,
                            "tx_hash": tx_hash,
                            "error_code": "chain_reorg",
                            "reason": reason,
                            "chain_status": "reorged",
                        }),
                    )
                    .await?;
            }
        }

        if let Some(job_id) = job_id {
            self.services
                .repo
                .mark_job_status(
                    job_id,
                    ChainAnchorJobStatus::Retrying,
                    Some(reason),
                    Some(self.services.chain_anchor.retry.initial_backoff_seconds as i64),
                )
                .await
                .map_err(|e| HandlerError::Transient(e.to_string()))?;
        }

        self.services
            .emit_chain_outbox(
                "chain.tx.failed.v1",
                "chain_transaction",
                None,
                json!({
                    "tx_hash": tx_hash,
                    "anchor_id": anchor_id,
                    "job_id": job_id,
                    "error_code": "chain_reorg",
                    "reason": reason,
                    "status": "reorged",
                }),
            )
            .await?;

        if let Some(anchor_id) = anchor_id {
            self.services
                .emit_chain_outbox(
                    "chain.anchor.failed.v1",
                    "chain_anchor",
                    Some(anchor_id),
                    json!({
                        "anchor_id": anchor_id,
                        "tx_hash": tx_hash,
                        "error_code": "chain_reorg",
                        "reason": reason,
                        "status": "reorged",
                    }),
                )
                .await?;
        }

        Ok(())
    }
}

#[async_trait]
impl EventHandler for ChainReceiptPollerHandler {
    fn name(&self) -> &'static str {
        "chain-receipt-poller"
    }

    fn interested_subjects(&self) -> &'static [&'static str] {
        &[
            "hermes.*.chain.tx.submitted.v1",
            "hermes.*.chain.receipt.poll.tick.v1",
        ]
    }

    async fn handle(
        &self,
        _ctx: HandlerContext,
        event: EventEnvelope,
    ) -> Result<HandlerResult, HandlerError> {
        let explicit_tx_hash = event.payload.get("tx_hash").and_then(|v| v.as_str());
        if let Some(tx_hash) = explicit_tx_hash {
            let result = self.process_tx_hash(tx_hash).await?;
            return match result {
                Some(value) => Ok(HandlerResult::Succeeded(value)),
                None => Err(HandlerError::Transient(format!(
                    "receipt not yet available for tx {tx_hash}"
                ))),
            };
        }

        let submitted = self
            .services
            .repo
            .list_submitted_transactions(64)
            .await
            .map_err(|e| HandlerError::Transient(e.to_string()))?;
        if submitted.is_empty() {
            return Ok(HandlerResult::Skipped(
                "no submitted transactions".to_string(),
            ));
        }

        let mut confirmed = 0_u64;
        let mut failed = 0_u64;
        let mut pending = 0_u64;

        for tx in submitted {
            let lock_key = format!(
                "{}:{}",
                self.services.subject("chain.tx.receipt.lock"),
                tx.tx_hash
            );
            let acquired = self
                .services
                .redis_lock(
                    &lock_key,
                    &event.event_id.to_string(),
                    std::time::Duration::from_secs(15),
                )
                .await?;
            if !acquired {
                continue;
            }
            let outcome = self.process_tx_hash(&tx.tx_hash).await?;
            self.services.redis_unlock(&lock_key).await;

            match outcome.and_then(|v| v.get("status").and_then(|s| s.as_str()).map(str::to_string))
            {
                Some(status) if status == "confirmed" => confirmed += 1,
                Some(status) if status == "failed" => failed += 1,
                _ => pending += 1,
            }
        }

        ChainHandlerServices::ok(json!({
            "processed": confirmed + failed + pending,
            "confirmed": confirmed,
            "failed": failed,
            "pending": pending,
        }))
    }
}

fn receipt_status_success(receipt: &Value) -> bool {
    matches!(
        receipt.get("status").and_then(|v| v.as_str()),
        Some("0x1") | Some("0x01")
    )
}

fn extract_revert_reason(receipt: &Value) -> Option<String> {
    receipt
        .get("revertReason")
        .and_then(|v| v.as_str())
        .map(str::to_string)
        .or_else(|| {
            receipt
                .get("status")
                .and_then(|v| v.as_str())
                .filter(|s| *s == "0x0" || *s == "0x00")
                .map(|_| "status=0x0".to_string())
        })
}

async fn should_mark_dead(
    job_id: Option<Uuid>,
    tx_hash: &str,
    services: &ChainHandlerServices,
) -> Result<bool, HandlerError> {
    let Some(job_id) = job_id else {
        return Ok(false);
    };
    let Some(job) = services
        .repo
        .get_job(job_id)
        .await
        .map_err(|e| HandlerError::Transient(e.to_string()))?
    else {
        return Ok(false);
    };

    let max_attempts = job.max_attempts.max(1);
    let exhausted = job.attempts >= max_attempts;
    if exhausted {
        if let Some(anchor_id) = job.anchor_id
            && let Some(anchor) = services
                .repo
                .get_anchor(anchor_id)
                .await
                .map_err(|e| HandlerError::Transient(e.to_string()))?
            && anchor.subject_type == "license"
            && let Some(proof) = services
                .repo
                .get_latest_license_proof(anchor.subject_id)
                .await
                .map_err(|e| HandlerError::Transient(e.to_string()))?
        {
            let reason = "max_attempts_exceeded";
            services
                .repo
                .mark_proof_failed(proof.id, reason, reason)
                .await
                .map_err(|e| HandlerError::Transient(e.to_string()))?;
            services
                .emit_chain_outbox(
                    "license.chain_failed.v1",
                    "license",
                    Some(anchor.subject_id),
                    json!({
                        "license_id": anchor.subject_id,
                        "proof_id": proof.id,
                        "anchor_id": anchor_id,
                        "tx_hash": tx_hash,
                        "error_code": reason,
                        "reason": reason,
                        "chain_status": "failed",
                    }),
                )
                .await?;
        }
        services
            .emit_chain_outbox(
                "chain.anchor.failed.v1",
                "chain_anchor_job",
                Some(job.id),
                json!({
                    "job_id": job.id,
                    "anchor_id": job.anchor_id,
                    "tx_hash": tx_hash,
                    "status": "dead",
                    "error_code": "max_attempts_exceeded",
                    "reason": "max_attempts_exceeded",
                }),
            )
            .await?;
    }
    Ok(exhausted)
}

fn hex_to_i64(value: &str) -> Option<i64> {
    i64::from_str_radix(value.trim_start_matches("0x"), 16).ok()
}
