use std::{
    net::TcpListener,
    process::{Child, Command, Stdio},
    time::Duration,
};

use alloy::primitives::{Address, Bytes, U256};
use infra_chain_evm::{AlloyEvmClient, EvmNetworkConfig, EvmWriteRequest};
use secrecy::SecretString;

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

#[tokio::test]
async fn submit_write_and_poll_receipt_against_anvil() {
    let port = free_port();
    let _anvil = start_anvil(port);
    let rpc_url = format!("http://127.0.0.1:{port}");

    let private_key =
        "0xac0974bec39a17e36ba4a6b4d238ff944bacb478cbed5efcae784d7bf4f2ff80".to_string();
    let client = AlloyEvmClient::new(EvmNetworkConfig {
        chain_id: 31337,
        rpc_url,
        anchor_private_key: SecretString::new(private_key.into()),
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

    let from: Address = "0xf39fd6e51aad88f6f4ce6ab8827279cfffb92266"
        .parse()
        .expect("parse from address");
    let to: Address = "0x70997970c51812dc3a010c7d01b50e0d17dc79c8"
        .parse()
        .expect("parse to address");

    let submitted = client
        .submit_write(&EvmWriteRequest {
            from,
            to,
            data: Bytes::new(),
            value_wei: U256::from(1u64),
            nonce: None,
        })
        .await
        .expect("submit write tx");
    assert!(!submitted.tx_hash.is_empty());
    assert!(!submitted.used_fallback_hash);

    let mut receipt = None;
    for _ in 0..60 {
        match client.get_transaction_receipt(&submitted.tx_hash).await {
            Ok(Some(found)) => {
                receipt = Some(found);
                break;
            }
            Ok(None) => {}
            Err(err) => panic!("receipt query failed: {err}"),
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }

    let receipt = receipt.expect("transaction receipt should be available");
    let status = receipt
        .get("status")
        .and_then(|v| v.as_str())
        .unwrap_or_default();
    assert!(
        status == "0x1" || status == "0x01",
        "transaction should be successful, got status={status}"
    );
    assert!(
        receipt
            .get("blockNumber")
            .and_then(|v| v.as_str())
            .is_some(),
        "receipt must include blockNumber"
    );
    assert_eq!(
        receipt
            .get("transactionHash")
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_ascii_lowercase(),
        submitted.tx_hash.to_ascii_lowercase(),
        "receipt tx hash should match submit result"
    );
}
