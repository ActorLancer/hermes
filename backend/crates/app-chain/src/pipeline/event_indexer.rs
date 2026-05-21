use alloy::primitives::keccak256;
use app_worker::{EventHandler, HandlerContext, HandlerError, HandlerResult};
use async_trait::async_trait;
use domain_events::EventEnvelope;
use ethabi::{Event, RawLog, Token};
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
                .await?
                .unwrap_or_else(|| "unknown_contract".to_string());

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
            let abi_json = load_contract_abi(&self.services, contract_key.as_str()).await?;
            let (event_name, decoded_args) = abi_json
                .as_ref()
                .and_then(|abi| {
                    decode_event_with_abi(contract_key.as_str(), event_signature, &log, abi)
                })
                .unwrap_or_else(|| {
                    let event_name = decode_event_name(contract_key.as_str(), event_signature)
                        .unwrap_or_else(|| format!("{}:{}", contract_key, event_signature));
                    let decoded_args = decode_event_args_fallback(&log);
                    (event_name, decoded_args)
                });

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
                    decoded_args,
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

async fn load_contract_abi(
    services: &ChainHandlerServices,
    contract_key: &str,
) -> Result<Option<Value>, HandlerError> {
    let row = sqlx::query_scalar::<_, Value>(
        r#"
        SELECT abi_json
        FROM chain_contracts
        WHERE contract_key = $1
          AND status IN ('active', 'draft')
        ORDER BY updated_at DESC
        LIMIT 1
        "#,
    )
    .bind(contract_key)
    .fetch_optional(services.repo.pool())
    .await
    .map_err(|e| HandlerError::Transient(e.to_string()))?;
    Ok(row)
}

async fn detect_contract_key(
    services: &ChainHandlerServices,
    address: &str,
) -> Result<Option<String>, HandlerError> {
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
            services
                .cache_contract_address(services.default_network.chain_id, key, value)
                .await?;
            return Ok(Some(key.to_string()));
        }
    }

    let keys = [
        "registry",
        "data_asset_certificate",
        "data_version_registry",
        "quality_profile_registry",
        "license_proof_registry",
        "access_grant_proof_registry",
        "delivery_proof_registry",
        "usage_merkle_anchor",
        "contract_automation_executor",
        "dispute_evidence_registry",
    ];

    for key in keys {
        if let Some(cached) = services
            .load_cached_contract_address(services.default_network.chain_id, key)
            .await?
            && cached.to_ascii_lowercase() == input
        {
            return Ok(Some(key.to_string()));
        }
    }

    if let Some(from_db) = sqlx::query_scalar::<_, String>(
        r#"
        SELECT c.contract_key
        FROM chain_contract_deployments d
        JOIN chain_contracts c ON c.id = d.contract_id
        JOIN chain_networks n ON n.id = d.network_id
        WHERE lower(d.address) = lower($1)
          AND n.chain_id = $2
          AND c.status IN ('active', 'draft')
          AND d.status IN ('deployed', 'verified')
        ORDER BY d.updated_at DESC
        LIMIT 1
        "#,
    )
    .bind(address)
    .bind(services.default_network.chain_id as i64)
    .fetch_optional(services.repo.pool())
    .await
    .map_err(|e| HandlerError::Transient(e.to_string()))?
    {
        services
            .cache_contract_address(services.default_network.chain_id, &from_db, address)
            .await?;
        return Ok(Some(from_db));
    }

    Ok(None)
}

fn hex_to_i64(value: &str) -> Option<i64> {
    i64::from_str_radix(value.trim_start_matches("0x"), 16).ok()
}

fn decode_event_name(contract_key: &str, signature_hash: &str) -> Option<String> {
    let known = [
        (
            "DataVersionAnchored(bytes32,bytes32,bytes32,bytes32,bytes32,bytes32,uint64)",
            "DataVersionAnchored",
        ),
        (
            "QualityProfileAnchored(bytes32,bytes32,bytes32,bytes32,uint16,uint64)",
            "QualityProfileAnchored",
        ),
        (
            "LicenseAnchored(bytes32,bytes32,bytes32,bytes32,bytes32,bytes32,bytes32,bytes32,uint64,uint64,uint64)",
            "LicenseAnchored",
        ),
        (
            "AccessGrantAnchored(bytes32,bytes32,bytes32,bytes32,bytes32,bytes32,uint64,uint64,uint64)",
            "AccessGrantAnchored",
        ),
        (
            "DownloadProofAnchored(bytes32,bytes32,bytes32,bytes32,bytes32,uint64,uint64)",
            "DownloadProofAnchored",
        ),
        (
            "UsageBatchAnchored(bytes32,bytes32,bytes32,uint64,uint64,uint32,bytes32,uint64)",
            "UsageBatchAnchored",
        ),
        (
            "AutomationActionScheduled(bytes32,bytes32,bytes32,bytes32,uint64,uint64)",
            "AutomationActionScheduled",
        ),
        (
            "AutomationActionExecuted(bytes32,bytes32,uint64)",
            "AutomationActionExecuted",
        ),
        (
            "DisputeEvidenceAnchored(bytes32,bytes32,bytes32,bytes32,bytes32,uint64)",
            "DisputeEvidenceAnchored",
        ),
        (
            "AssetCertificateMinted(uint256,bytes32,bytes32,bytes32,bytes32,address)",
            "AssetCertificateMinted",
        ),
    ];

    let normalized = signature_hash.to_ascii_lowercase();
    for (sig, name) in known {
        if format!("0x{}", hex::encode(keccak256(sig.as_bytes()))).to_ascii_lowercase()
            == normalized
        {
            return Some(format!("{contract_key}:{name}"));
        }
    }
    None
}

fn decode_event_with_abi(
    contract_key: &str,
    signature_hash: &str,
    log: &Value,
    abi_json: &Value,
) -> Option<(String, Value)> {
    let abi_entries = abi_json.as_array()?;
    let normalized_signature = signature_hash.to_ascii_lowercase();
    for entry in abi_entries {
        if entry.get("type").and_then(|v| v.as_str()) != Some("event") {
            continue;
        }
        let event: Event = serde_json::from_value(entry.clone()).ok()?;
        let event_signature = format!("0x{}", hex::encode(event.signature().as_bytes()));
        if event_signature.to_ascii_lowercase() != normalized_signature {
            continue;
        }

        let topics = log
            .get("topics")
            .and_then(|v| v.as_array())
            .map(|items| {
                items
                    .iter()
                    .filter_map(|item| item.as_str())
                    .filter_map(parse_topic)
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        let data = log
            .get("data")
            .and_then(|v| v.as_str())
            .and_then(parse_hex_bytes)
            .unwrap_or_default();
        let parsed = event.parse_log(RawLog { topics, data }).ok()?;
        let mut args = serde_json::Map::new();
        for param in parsed.params {
            args.insert(param.name, token_to_json(&param.value));
        }
        return Some((
            format!("{contract_key}:{}", event.name),
            Value::Object(args),
        ));
    }
    None
}

fn parse_topic(hex_value: &str) -> Option<ethabi::ethereum_types::H256> {
    let bytes = parse_hex_bytes(hex_value)?;
    if bytes.len() != 32 {
        return None;
    }
    Some(ethabi::ethereum_types::H256::from_slice(&bytes))
}

fn parse_hex_bytes(hex_value: &str) -> Option<Vec<u8>> {
    hex::decode(hex_value.trim_start_matches("0x")).ok()
}

fn token_to_json(token: &Token) -> Value {
    match token {
        Token::Address(address) => Value::String(format!("{:#x}", address)),
        Token::FixedBytes(bytes) | Token::Bytes(bytes) => {
            Value::String(format!("0x{}", hex::encode(bytes)))
        }
        Token::Int(value) | Token::Uint(value) => Value::String(value.to_string()),
        Token::Bool(value) => Value::Bool(*value),
        Token::String(value) => Value::String(value.clone()),
        Token::FixedArray(items) | Token::Array(items) => {
            Value::Array(items.iter().map(token_to_json).collect())
        }
        Token::Tuple(items) => Value::Array(items.iter().map(token_to_json).collect()),
    }
}

fn decode_event_args_fallback(log: &Value) -> Value {
    let topics = log
        .get("topics")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let indexed = topics
        .iter()
        .skip(1)
        .filter_map(|v| v.as_str().map(str::to_string))
        .collect::<Vec<_>>();

    let data_words = log
        .get("data")
        .and_then(|v| v.as_str())
        .map(split_data_words)
        .unwrap_or_default();

    json!({
        "indexed_topics": indexed,
        "data_words": data_words,
    })
}

fn split_data_words(data_hex: &str) -> Vec<String> {
    let raw = data_hex.trim_start_matches("0x");
    if raw.is_empty() {
        return Vec::new();
    }
    raw.as_bytes()
        .chunks(64)
        .filter_map(|chunk| std::str::from_utf8(chunk).ok())
        .map(|word| format!("0x{}", word))
        .collect()
}

#[cfg(test)]
mod tests {
    use alloy::primitives::keccak256;

    use super::decode_event_with_abi;

    fn topic_from_address(address: &str) -> String {
        let raw = address.trim_start_matches("0x").to_ascii_lowercase();
        format!("0x{}{}", "0".repeat(64 - raw.len()), raw)
    }

    #[test]
    fn decode_event_with_abi_uses_structured_fields() {
        let abi = serde_json::json!([
            {
                "anonymous": false,
                "inputs": [
                    {"indexed": true, "internalType": "address", "name": "from", "type": "address"},
                    {"indexed": true, "internalType": "address", "name": "to", "type": "address"},
                    {"indexed": false, "internalType": "uint256", "name": "value", "type": "uint256"}
                ],
                "name": "Transfer",
                "type": "event"
            }
        ]);
        let sig = format!(
            "0x{}",
            hex::encode(keccak256("Transfer(address,address,uint256)".as_bytes()))
        );
        let from = "0xf39fd6e51aad88f6f4ce6ab8827279cfffb92266";
        let to = "0x70997970c51812dc3a010c7d01b50e0d17dc79c8";
        let data = format!("0x{:064x}", 42_u64);
        let log = serde_json::json!({
            "topics": [sig, topic_from_address(from), topic_from_address(to)],
            "data": data,
        });

        let (event_name, decoded) = decode_event_with_abi(
            "erc20",
            &format!(
                "0x{}",
                hex::encode(keccak256("Transfer(address,address,uint256)".as_bytes()))
            ),
            &log,
            &abi,
        )
        .expect("decode with ABI");

        assert_eq!(event_name, "erc20:Transfer");
        assert_eq!(
            decoded
                .get("from")
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .to_ascii_lowercase(),
            from
        );
        assert_eq!(
            decoded
                .get("to")
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .to_ascii_lowercase(),
            to
        );
        assert_eq!(decoded.get("value").and_then(|v| v.as_str()), Some("42"),);
    }
}
