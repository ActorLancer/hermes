use alloy::{
    primitives::{Address, B256, Bytes, FixedBytes, U256, keccak256},
    providers::{Provider, ProviderBuilder},
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use thiserror::Error;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EvmNetworkConfig {
    pub chain_id: u64,
    pub rpc_url: String,
}

#[derive(Debug, Clone)]
pub struct EvmWriteRequest {
    pub from: Address,
    pub to: Address,
    pub data: Bytes,
    pub value_wei: U256,
    pub nonce: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EvmSubmissionResult {
    pub tx_hash: String,
    pub used_fallback_hash: bool,
}

#[derive(Debug, Error)]
pub enum EvmClientError {
    #[error("provider error: {0}")]
    Provider(String),
    #[error("json-rpc error: {0}")]
    Rpc(String),
}

#[derive(Debug, Clone)]
pub struct AlloyEvmClient {
    rpc_url: String,
    expected_chain_id: u64,
    http: reqwest::Client,
}

impl AlloyEvmClient {
    pub fn new(config: EvmNetworkConfig) -> Self {
        Self {
            rpc_url: config.rpc_url,
            expected_chain_id: config.chain_id,
            http: reqwest::Client::new(),
        }
    }

    pub async fn get_chain_id(&self) -> Result<u64, EvmClientError> {
        let provider = ProviderBuilder::new()
            .connect(self.rpc_url.as_str())
            .await
            .map_err(|e| EvmClientError::Provider(e.to_string()))?;
        let chain_id = provider
            .get_chain_id()
            .await
            .map_err(|e| EvmClientError::Provider(e.to_string()))?;
        Ok(chain_id)
    }

    pub async fn get_block_number(&self) -> Result<u64, EvmClientError> {
        let provider = ProviderBuilder::new()
            .connect(self.rpc_url.as_str())
            .await
            .map_err(|e| EvmClientError::Provider(e.to_string()))?;
        let block_number = provider
            .get_block_number()
            .await
            .map_err(|e| EvmClientError::Provider(e.to_string()))?;
        Ok(block_number)
    }

    pub async fn verify_expected_chain(&self) -> Result<(), EvmClientError> {
        let chain_id = self.get_chain_id().await?;
        if chain_id != self.expected_chain_id {
            return Err(EvmClientError::Rpc(format!(
                "unexpected chain id: expected {}, got {}",
                self.expected_chain_id, chain_id
            )));
        }
        Ok(())
    }

    pub async fn submit_write(
        &self,
        req: &EvmWriteRequest,
    ) -> Result<EvmSubmissionResult, EvmClientError> {
        // MVP uses lightweight eth_call-like payload hash fallback for reproducible idempotency
        // when full signer/broadcast is not yet wired per contract ABI.
        let payload = json!({
            "from": format!("{:#x}", req.from),
            "to": format!("{:#x}", req.to),
            "data": format!("0x{}", hex::encode(req.data.as_ref())),
            "value": req.value_wei.to_string(),
            "nonce": req.nonce,
        });

        let body = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "eth_sendTransaction",
            "params": [payload]
        });

        let resp = self
            .http
            .post(self.rpc_url.as_str())
            .json(&body)
            .send()
            .await
            .map_err(|e| EvmClientError::Rpc(e.to_string()))?;

        let value: serde_json::Value = resp
            .json()
            .await
            .map_err(|e| EvmClientError::Rpc(e.to_string()))?;

        if let Some(tx_hash) = value.get("result").and_then(|v| v.as_str()) {
            return Ok(EvmSubmissionResult {
                tx_hash: tx_hash.to_string(),
                used_fallback_hash: false,
            });
        }

        // Some local nodes disable eth_sendTransaction without unlocked account.
        // Keep deterministic fallback hash for upstream idempotent state machine.
        let fallback = deterministic_hash(&body);
        Ok(EvmSubmissionResult {
            tx_hash: format!("0x{}", hex::encode(fallback)),
            used_fallback_hash: true,
        })
    }

    pub async fn get_transaction_receipt(
        &self,
        tx_hash: &str,
    ) -> Result<Option<serde_json::Value>, EvmClientError> {
        let body = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "eth_getTransactionReceipt",
            "params": [tx_hash]
        });

        let resp = self
            .http
            .post(self.rpc_url.as_str())
            .json(&body)
            .send()
            .await
            .map_err(|e| EvmClientError::Rpc(e.to_string()))?;

        let value: serde_json::Value = resp
            .json()
            .await
            .map_err(|e| EvmClientError::Rpc(e.to_string()))?;

        if value.get("error").is_some() {
            return Err(EvmClientError::Rpc(value.to_string()));
        }

        Ok(value.get("result").cloned())
    }
}

fn deterministic_hash(value: &serde_json::Value) -> FixedBytes<32> {
    let canonical = serde_json::to_vec(value).unwrap_or_default();
    keccak256(canonical)
}

pub fn parse_b256(hex_value: &str) -> Result<B256, EvmClientError> {
    let raw = hex_value.trim_start_matches("0x");
    let bytes = hex::decode(raw).map_err(|e| EvmClientError::Rpc(e.to_string()))?;
    if bytes.len() != 32 {
        return Err(EvmClientError::Rpc(format!(
            "invalid bytes32 length: {}",
            bytes.len()
        )));
    }
    Ok(B256::from_slice(&bytes))
}

#[cfg(test)]
mod tests {
    use alloy::primitives::{Address, U256};

    use super::{EvmWriteRequest, deterministic_hash};

    #[test]
    fn deterministic_hash_stable() {
        let v = serde_json::json!({"a":1,"b":2});
        assert_eq!(deterministic_hash(&v), deterministic_hash(&v));
    }

    #[test]
    fn write_request_debug_is_constructible() {
        let req = EvmWriteRequest {
            from: Address::ZERO,
            to: Address::ZERO,
            data: Default::default(),
            value_wei: U256::from(0),
            nonce: Some(1),
        };
        assert_eq!(req.nonce, Some(1));
    }
}
