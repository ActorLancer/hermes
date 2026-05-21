use std::{
    net::TcpListener,
    process::{Child, Command, Stdio},
    time::Duration,
};

use alloy::primitives::{Address, Bytes, U256};
use infra_chain_evm::{AlloyEvmClient, EvmClientError, EvmNetworkConfig, EvmWriteRequest};
use secrecy::SecretString;
use serde_json::Value;

const ANVIL_ACCOUNT0_PRIVKEY: &str =
    "0xac0974bec39a17e36ba4a6b4d238ff944bacb478cbed5efcae784d7bf4f2ff80";
const ANVIL_ACCOUNT1_PRIVKEY: &str =
    "0x59c6995e998f97a5a0044966f094538e8f7f1b89f5f8a3f1f8f6a6d4f9f2fcb9";
const ALWAYS_REVERT_CREATION_BYTECODE: &str = "0x6005600c60003960056000f360006000fd";

struct AnvilProcess {
    child: Child,
}

impl Drop for AnvilProcess {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn free_port() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind ephemeral port");
    listener.local_addr().expect("read local addr").port()
}

fn start_anvil(port: u16) -> AnvilProcess {
    let child = Command::new("anvil")
        .arg("--port")
        .arg(port.to_string())
        .arg("--chain-id")
        .arg("31337")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("failed to start anvil; ensure Foundry is installed and `anvil` is in PATH");
    AnvilProcess { child }
}

fn deploy_always_revert_contract(rpc_url: &str) -> String {
    let output = Command::new("cast")
        .arg("send")
        .arg("--private-key")
        .arg(ANVIL_ACCOUNT0_PRIVKEY)
        .arg("--rpc-url")
        .arg(rpc_url)
        .arg("--create")
        .arg(ALWAYS_REVERT_CREATION_BYTECODE)
        .arg("--json")
        .output()
        .expect("failed to run cast send --create");
    assert!(
        output.status.success(),
        "cast send --create failed: stdout={}, stderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout).to_string();
    let parsed: Value = serde_json::from_str(&stdout).expect("cast output should be json");
    let addr = parsed
        .get("contractAddress")
        .and_then(|v| v.as_str())
        .or_else(|| parsed.get("deployedTo").and_then(|v| v.as_str()))
        .expect("missing contract address in cast output");
    addr.to_string()
}

#[tokio::test]
async fn submit_write_reverted_tx_returns_revert_error() {
    let port = free_port();
    let _anvil = start_anvil(port);
    let rpc_url = format!("http://127.0.0.1:{port}");

    let client = AlloyEvmClient::new(EvmNetworkConfig {
        chain_id: 31337,
        rpc_url: rpc_url.clone(),
        anchor_private_key: SecretString::new(ANVIL_ACCOUNT1_PRIVKEY.to_string().into()),
    });

    let mut chain_ok = false;
    for _ in 0..40 {
        if client.verify_expected_chain().await.is_ok() {
            chain_ok = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    assert!(chain_ok, "anvil did not become ready in time");

    let contract_address = deploy_always_revert_contract(&rpc_url);
    let from: Address = "0x70997970c51812dc3a010c7d01b50e0d17dc79c8"
        .parse()
        .expect("parse from address");
    let to: Address = contract_address
        .parse()
        .expect("parse deployed contract address");

    let result = client
        .submit_write(&EvmWriteRequest {
            from,
            to,
            data: Bytes::from(vec![0xde, 0xad, 0xbe, 0xef]),
            value_wei: U256::ZERO,
            nonce: None,
        })
        .await;

    match result {
        Err(EvmClientError::Rpc(msg)) => {
            assert!(
                msg.to_ascii_lowercase().contains("reverted"),
                "rpc error should indicate revert, got: {msg}"
            );
        }
        Err(other) => panic!("unexpected evm error type: {other}"),
        Ok(ok) => panic!("expected revert error, got success tx={}", ok.tx_hash),
    }
}
