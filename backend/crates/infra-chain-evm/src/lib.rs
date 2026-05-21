use alloy::{
    network::TransactionBuilder,
    primitives::{Address, B256, Bytes, U256},
    providers::{Provider, ProviderBuilder},
    rpc::types::TransactionRequest,
    signers::local::PrivateKeySigner,
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use thiserror::Error;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EvmNetworkConfig {
    pub chain_id: u64,
    pub rpc_url: String,
    pub anchor_private_key: String,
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
    anchor_private_key: String,
}

impl AlloyEvmClient {
    pub fn new(config: EvmNetworkConfig) -> Self {
        Self {
            rpc_url: config.rpc_url,
            expected_chain_id: config.chain_id,
            http: reqwest::Client::new(),
            anchor_private_key: config.anchor_private_key,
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
        let signer: PrivateKeySigner = self
            .anchor_private_key
            .parse()
            .map_err(|e| EvmClientError::Rpc(format!("invalid anchor private key: {e}")))?;
        let rpc_url = self
            .rpc_url
            .parse()
            .map_err(|e| EvmClientError::Rpc(format!("invalid rpc url: {e}")))?;
        let provider = ProviderBuilder::new().wallet(signer).connect_http(rpc_url);

        let mut tx = TransactionRequest::default()
            .with_from(req.from)
            .with_to(req.to)
            .with_chain_id(self.expected_chain_id)
            .with_input(req.data.clone())
            .with_value(req.value_wei);
        if let Some(nonce) = req.nonce {
            tx = tx.with_nonce(nonce);
        }

        let pending = provider
            .send_transaction(tx)
            .await
            .map_err(|e| EvmClientError::Rpc(e.to_string()))?;
        let tx_hash = format!("{:#x}", *pending.tx_hash());

        Ok(EvmSubmissionResult {
            tx_hash,
            used_fallback_hash: false,
        })
    }

    pub async fn get_transaction_count(&self, address: Address) -> Result<u64, EvmClientError> {
        let body = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "eth_getTransactionCount",
            "params": [format!("{:#x}", address), "pending"]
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
        if let Some(err) = value.get("error") {
            return Err(EvmClientError::Rpc(err.to_string()));
        }
        let nonce_hex = value
            .get("result")
            .and_then(|v| v.as_str())
            .ok_or_else(|| {
                EvmClientError::Rpc("eth_getTransactionCount missing result".to_string())
            })?;
        u64::from_str_radix(nonce_hex.trim_start_matches("0x"), 16)
            .map_err(|e| EvmClientError::Rpc(e.to_string()))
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

#[cfg(test)]
fn deterministic_hash(value: &serde_json::Value) -> alloy::primitives::FixedBytes<32> {
    let canonical = serde_json::to_vec(value).unwrap_or_default();
    alloy::primitives::keccak256(canonical)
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
