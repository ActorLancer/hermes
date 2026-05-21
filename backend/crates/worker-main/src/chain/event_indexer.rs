use app_worker::{EventHandler, HandlerContext, HandlerError, HandlerResult};
use async_trait::async_trait;
use domain_events::EventEnvelope;
use infra_chain_postgres::InsertContractEventInput;
use serde_json::{Value, json};

use super::ChainHandlerServices;

#[derive(Clone)]
pub struct ChainEventIndexerHandler {
    services: ChainHandlerServices,
}

impl ChainEventIndexerHandler {
    pub fn new(services: ChainHandlerServices) -> Self {
        Self { services }
    }
}

#[async_trait]
impl EventHandler for ChainEventIndexerHandler {
    fn name(&self) -> &'static str {
        "chain-event-indexer"
    }

    fn interested_subjects(&self) -> &'static [&'static str] {
        &["hermes.*.chain.tx.confirmed.v1"]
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
                "receipt not found while indexing tx {}",
                tx_hash
            )));
        };

        let network_id = self.services.ensure_network_id().await?;
        let logs = receipt
            .get("logs")
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default();

        let mut inserted = 0_u64;
        for log in logs {
            let contract_address = log
                .get("address")
                .and_then(|v| v.as_str())
                .unwrap_or_default();
            if contract_address.is_empty() {
                continue;
            }
            let contract_key = detect_contract_key(&self.services, contract_address)
                .unwrap_or("unknown_contract")
                .to_string();

            let block_number = log
                .get("blockNumber")
                .and_then(|v| v.as_str())
                .and_then(hex_to_i64)
                .unwrap_or_default();
            let block_hash = log
                .get("blockHash")
                .and_then(|v| v.as_str())
                .unwrap_or_default();
            let log_index = log
                .get("logIndex")
                .and_then(|v| v.as_str())
                .and_then(hex_to_i64)
                .unwrap_or_default();

            let event_signature = log
                .get("topics")
                .and_then(|v| v.as_array())
                .and_then(|v| v.first())
                .and_then(|v| v.as_str())
                .unwrap_or_default();
            let event_name = format!("{}:{}", contract_key, event_signature);

            self.services
                .repo
                .insert_contract_event(&InsertContractEventInput {
                    network_id,
                    contract_address: contract_address.to_string(),
                    contract_key: contract_key.clone(),
                    event_name,
                    event_signature: event_signature.to_string(),
                    tx_hash: tx_hash.to_string(),
                    block_number,
                    block_hash: block_hash.to_string(),
                    log_index,
                    decoded_args: json!({"topics": log.get("topics").cloned().unwrap_or(Value::Null)}),
                    raw_log: log,
                })
                .await
                .map_err(|e| HandlerError::Transient(e.to_string()))?;
            inserted += 1;
        }

        self.services
            .emit_chain_outbox(
                "chain.contract.event_detected.v1",
                "chain_transaction",
                None,
                json!({
                    "tx_hash": tx_hash,
                    "events": inserted,
                }),
            )
            .await?;

        ChainHandlerServices::ok(json!({
            "tx_hash": tx_hash,
            "events_indexed": inserted,
        }))
    }
}

fn detect_contract_key<'a>(services: &'a ChainHandlerServices, address: &str) -> Option<&'a str> {
    let input = address.to_ascii_lowercase();

    let pairs = [
        ("registry", services.chain_contracts.registry.as_str()),
        (
            "data_asset_certificate",
            services.chain_contracts.data_asset_certificate.as_str(),
        ),
        (
            "data_version_registry",
            services.chain_contracts.data_version_registry.as_str(),
        ),
        (
            "quality_profile_registry",
            services.chain_contracts.quality_profile_registry.as_str(),
        ),
        (
            "license_proof_registry",
            services.chain_contracts.license_proof_registry.as_str(),
        ),
        (
            "access_grant_proof_registry",
            services
                .chain_contracts
                .access_grant_proof_registry
                .as_str(),
        ),
        (
            "delivery_proof_registry",
            services.chain_contracts.delivery_proof_registry.as_str(),
        ),
        (
            "usage_merkle_anchor",
            services.chain_contracts.usage_merkle_anchor.as_str(),
        ),
        (
            "contract_automation_executor",
            services
                .chain_contracts
                .contract_automation_executor
                .as_str(),
        ),
        (
            "dispute_evidence_registry",
            services.chain_contracts.dispute_evidence_registry.as_str(),
        ),
    ];

    for (key, value) in pairs {
        if value.to_ascii_lowercase() == input {
            return Some(key);
        }
    }
    None
}

fn hex_to_i64(value: &str) -> Option<i64> {
    i64::from_str_radix(value.trim_start_matches("0x"), 16).ok()
}
