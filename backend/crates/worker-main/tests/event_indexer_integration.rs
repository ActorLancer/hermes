use std::{
    path::PathBuf,
    process::{Command, Stdio},
    time::Duration,
};

use app_worker::{EventHandler, HandlerContext};
use domain_events::EventEnvelope;
use infra_config::AppConfig;
use infra_db::{connect_database, run_migrations};
use serde_json::{Value, json};
use serial_test::serial;
use time::OffsetDateTime;
use uuid::Uuid;
use worker_main::chain::{ChainEventIndexerHandler, ChainHandlerServices};

fn run_command(mut command: Command, label: &str) -> String {
    let output = command
        .output()
        .unwrap_or_else(|e| panic!("{label} failed to start: {e}"));
    if !output.status.success() {
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        panic!(
            "{label} failed (status={}):\nstdout:\n{}\nstderr:\n{}",
            output.status, stdout, stderr
        );
    }
    String::from_utf8_lossy(&output.stdout).trim().to_string()
}

fn extract_tx_hash(raw: &str) -> Option<String> {
    if let Ok(v) = serde_json::from_str::<Value>(raw) {
        if let Some(s) = v.get("transactionHash").and_then(|x| x.as_str()) {
            return Some(s.to_string());
        }
        if let Some(s) = v.get("hash").and_then(|x| x.as_str()) {
            return Some(s.to_string());
        }
    }

    for token in raw.split(|c: char| c.is_whitespace() || c == '"' || c == ',' || c == ':') {
        if token.len() == 66
            && token.starts_with("0x")
            && token.chars().skip(2).all(|c| c.is_ascii_hexdigit())
        {
            return Some(token.to_string());
        }
    }
    None
}

fn bytes32_seed(seed: &str) -> String {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    hasher.update(seed.as_bytes());
    let out = hasher.finalize();
    format!("0x{}", hex::encode(out))
}

fn repo_root_from_manifest() -> PathBuf {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let backend_dir = manifest_dir
        .parent()
        .and_then(|p| p.parent())
        .expect("resolve backend dir");
    backend_dir
        .parent()
        .expect("resolve repo dir")
        .to_path_buf()
}

#[tokio::test]
#[serial]
async fn event_indexer_deployed_contract_event_is_decoded_with_structured_args() {
    let repo_dir = repo_root_from_manifest();
    let repo_dir_str = repo_dir.display().to_string();

    let mut stack_up = Command::new("make");
    stack_up
        .arg("-C")
        .arg(&repo_dir_str)
        .arg("dev-stack-up")
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    run_command(stack_up, "make dev-stack-up");

    let mut deploy = Command::new("bash");
    deploy.arg("-lc").arg(format!(
        "cd '{}' && set -a && source ./backend/.env && set +a && ./scripts/deploy-local-contracts.sh",
        repo_dir_str
    ));
    run_command(deploy, "deploy-local-contracts.sh");

    let cfg = AppConfig::load().expect("load config");
    let db = connect_database(&cfg.database).await.expect("connect db");
    run_migrations(&db.orm).await.expect("run migrations");
    let pool = db.sqlx.expect("sqlx pool");

    let chain_id = cfg
        .chain_anchor
        .networks
        .get(cfg.chain_anchor.default_network.as_str())
        .expect("default chain network")
        .chain_id as i64;
    let deployed_address: String = sqlx::query_scalar(
        r#"
        SELECT d.address
        FROM chain_contract_deployments d
        JOIN chain_contracts c ON c.id = d.contract_id
        JOIN chain_networks n ON n.id = d.network_id
        WHERE c.contract_key = 'data_version_registry'
          AND n.chain_id = $1
        ORDER BY d.updated_at DESC
        LIMIT 1
        "#,
    )
    .bind(chain_id)
    .fetch_one(&pool)
    .await
    .expect("load deployed data_version_registry address");

    let default_network = cfg
        .chain_anchor
        .networks
        .get(cfg.chain_anchor.default_network.as_str())
        .expect("default network");
    let rpc_url = default_network.rpc_url.clone();
    let private_key = std::env::var(&cfg.chain_anchor.wallets.anchor.private_key_env)
        .expect("chain anchor private key env");

    let seed = format!("event-it-{}", Uuid::now_v7());
    let args = [
        bytes32_seed(&format!("{seed}-asset")),
        bytes32_seed(&format!("{seed}-version")),
        bytes32_seed(&format!("{seed}-root")),
        bytes32_seed(&format!("{seed}-manifest")),
        bytes32_seed(&format!("{seed}-schema")),
        bytes32_seed(&format!("{seed}-metadata")),
    ];
    let mut anchor_tx = Command::new("cast");
    anchor_tx
        .arg("send")
        .arg(&deployed_address)
        .arg("anchorVersion(bytes32,bytes32,bytes32,bytes32,bytes32,bytes32)")
        .arg(&args[0])
        .arg(&args[1])
        .arg(&args[2])
        .arg(&args[3])
        .arg(&args[4])
        .arg(&args[5])
        .arg("--private-key")
        .arg(&private_key)
        .arg("--rpc-url")
        .arg(&rpc_url)
        .arg("--json");
    let anchor_out = run_command(anchor_tx, "cast send anchorVersion");
    let tx_hash = extract_tx_hash(&anchor_out).expect("extract tx hash from cast output");

    let mut chain_contracts = cfg.chain_contracts.clone();
    chain_contracts.data_version_registry = deployed_address.to_ascii_lowercase();
    let services = ChainHandlerServices::new(
        pool.clone(),
        None,
        format!("{:?}", cfg.app.app_env).to_lowercase(),
        cfg.chain_anchor.clone(),
        chain_contracts,
    )
    .expect("build chain services");
    let handler = ChainEventIndexerHandler::new(services.clone());

    let mut has_receipt = false;
    for _ in 0..30 {
        match services.evm.get_transaction_receipt(&tx_hash).await {
            Ok(Some(_)) => {
                has_receipt = true;
                break;
            }
            Ok(None) => tokio::time::sleep(Duration::from_millis(200)).await,
            Err(e) => panic!("query receipt failed: {e}"),
        }
    }
    assert!(has_receipt, "tx receipt not available in time: {tx_hash}");

    let env_name = format!("{:?}", cfg.app.app_env).to_lowercase();
    let event = EventEnvelope {
        event_id: Uuid::now_v7(),
        event_type: "chain.tx.confirmed.v1".to_string(),
        event_version: 1,
        subject: format!("hermes.{env_name}.chain.tx.confirmed.v1"),
        occurred_at: OffsetDateTime::now_utc(),
        producer: "worker-main-it".to_string(),
        tenant_id: None,
        actor_user_id: None,
        correlation_id: Some(format!("it-{seed}")),
        causation_id: None,
        aggregate_type: Some("chain_transaction".to_string()),
        aggregate_id: None,
        payload: json!({ "tx_hash": tx_hash }),
        metadata: json!({}),
    };

    handler
        .handle(HandlerContext { request_id: None }, event)
        .await
        .expect("event indexer handler should succeed");

    let decoded_args: Value = sqlx::query_scalar(
        r#"
        SELECT decoded_args
        FROM chain_contract_events
        WHERE tx_hash = $1
          AND contract_key = 'data_version_registry'
          AND event_name LIKE 'data_version_registry:%'
        ORDER BY created_at DESC
        LIMIT 1
        "#,
    )
    .bind(tx_hash)
    .fetch_one(&pool)
    .await
    .expect("load decoded args");

    assert!(
        decoded_args.get("data_words").is_none(),
        "decoded args should be ABI-structured, not fallback data_words"
    );
    assert!(
        decoded_args.get("assetUidHash").is_some(),
        "decoded args should include event field assetUidHash"
    );
    assert!(
        decoded_args.get("versionUidHash").is_some(),
        "decoded args should include event field versionUidHash"
    );
}
