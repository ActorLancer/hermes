use app_worker::{EventHandler, HandlerContext, HandlerError, HandlerResult};
use async_trait::async_trait;
use domain_events::EventEnvelope;
use infra_chain_postgres::ChainAnchorJobStatus;
use serde_json::{Value, json};

use super::ChainHandlerServices;

#[derive(Clone)]
pub struct ChainReceiptPollerHandler {
    services: ChainHandlerServices,
}

impl ChainReceiptPollerHandler {
    pub fn new(services: ChainHandlerServices) -> Self {
        Self { services }
    }
}

#[async_trait]
impl EventHandler for ChainReceiptPollerHandler {
    fn name(&self) -> &'static str {
        "chain-receipt-poller"
    }

    fn interested_subjects(&self) -> &'static [&'static str] {
        &["hermes.*.chain.tx.submitted.v1"]
    }

    async fn handle(
        &self,
        _ctx: HandlerContext,
        event: EventEnvelope,
    ) -> Result<HandlerResult, HandlerError> {
        let tx_hash = event
            .payload
            .get("tx_hash")
            .and_then(|v| v.as_str())
            .ok_or_else(|| HandlerError::InvalidPayload("missing tx_hash".to_string()))?;

        let receipt = self
            .services
            .evm
            .get_transaction_receipt(tx_hash)
            .await
            .map_err(|e| HandlerError::Transient(e.to_string()))?;

        let Some(receipt) = receipt else {
            return Err(HandlerError::Transient(format!(
                "receipt not yet available for tx {}",
                tx_hash
            )));
        };

        let Some(tx) = self
            .services
            .repo
            .get_transaction_by_hash(tx_hash)
            .await
            .map_err(|e| HandlerError::Transient(e.to_string()))?
        else {
            return Ok(HandlerResult::Skipped(format!(
                "transaction {} not found",
                tx_hash
            )));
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

            return ChainHandlerServices::ok(json!({
                "tx_hash": tx_hash,
                "status": "confirmed",
                "block_number": block_number,
            }));
        }

        let fail_reason = extract_revert_reason(&receipt)
            .unwrap_or_else(|| "transaction reverted on chain".to_string());
        self.services
            .repo
            .mark_transaction_failed(tx_hash, &fail_reason)
            .await
            .map_err(|e| HandlerError::Transient(e.to_string()))?;

        if let Some(anchor_id) = tx.anchor_id {
            self.services
                .repo
                .mark_anchor_failed(anchor_id, "reverted", &fail_reason)
                .await
                .map_err(|e| HandlerError::Transient(e.to_string()))?;

            self.services
                .emit_chain_outbox(
                    "chain.anchor.failed.v1",
                    "chain_anchor",
                    Some(anchor_id),
                    json!({
                        "anchor_id": anchor_id,
                        "tx_hash": tx_hash,
                        "reason": fail_reason,
                    }),
                )
                .await?;
        }

        if let Some(job_id) = tx.job_id {
            self.services
                .repo
                .mark_job_status(
                    job_id,
                    ChainAnchorJobStatus::Failed,
                    Some(&fail_reason),
                    Some(self.services.chain_anchor.retry.initial_backoff_seconds as i64),
                )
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
                    "reason": fail_reason,
                }),
            )
            .await?;

        ChainHandlerServices::ok(json!({
            "tx_hash": tx_hash,
            "status": "failed",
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

fn hex_to_i64(value: &str) -> Option<i64> {
    i64::from_str_radix(value.trim_start_matches("0x"), 16).ok()
}
