use infra_chain_postgres::{
    ChainPostgresRepository, CreateAnchorInput, CreateAnchorJobInput, CreateTransactionInput,
};
use infra_config::AppConfig;
use infra_db::{connect_database, run_migrations};
use serde_json::json;
use serial_test::serial;
use sqlx::Row;
use std::sync::Arc;
use time::OffsetDateTime;
use tokio::sync::{Barrier, OnceCell};
use uuid::Uuid;

static TEST_DB_MIGRATIONS: OnceCell<()> = OnceCell::const_new();

async fn setup_repo() -> (sqlx::PgPool, ChainPostgresRepository) {
    let cfg = AppConfig::load().expect("config load");
    let db = connect_database(&cfg.database).await.expect("db connect");
    TEST_DB_MIGRATIONS
        .get_or_init(|| async {
            run_migrations(&db.orm).await.expect("run migrations");
        })
        .await;
    let pool = db.sqlx.expect("sqlx pool");
    let repo = ChainPostgresRepository::new(pool.clone());
    (pool, repo)
}

async fn create_network(pool: &sqlx::PgPool, suffix: &str) -> Uuid {
    let row = sqlx::query(
        r#"
        INSERT INTO chain_networks (
            chain_key, chain_id, name, rpc_url, explorer_base_url,
            environment, status, finality_confirmations, tx_timeout_seconds,
            created_at, updated_at
        ) VALUES (
            $1, $2, $3, $4, $5,
            'local', 'active', 1, 120,
            NOW(), NOW()
        )
        RETURNING id
        "#,
    )
    .bind(format!("test-network-{suffix}-{}", Uuid::now_v7()))
    .bind(900_000_i64 + (Uuid::now_v7().as_u128() % 10_000) as i64)
    .bind(format!("test-network-{suffix}"))
    .bind("http://127.0.0.1:8545")
    .bind("http://127.0.0.1:8545")
    .fetch_one(pool)
    .await
    .expect("insert chain network");
    row.get("id")
}

fn anchor_input(network_id: Uuid, idempotency_key: &str) -> CreateAnchorInput {
    CreateAnchorInput {
        network_id,
        anchor_type: "license".to_string(),
        subject_type: "license".to_string(),
        subject_id: Uuid::now_v7(),
        subject_uid_hash: "0xsubjecthash".to_string(),
        payload_hash: "0xpayloadhash".to_string(),
        merkle_root: None,
        manifest_hash: None,
        contract_key: "license_proof_registry".to_string(),
        contract_address: "0x0000000000000000000000000000000000000001".to_string(),
        contract_method: "anchorLicense".to_string(),
        idempotency_key: idempotency_key.to_string(),
    }
}

fn unique_tx_hash() -> String {
    let id = Uuid::now_v7();
    let mut bytes = [0_u8; 32];
    bytes[..16].copy_from_slice(id.as_bytes());
    bytes[16..].copy_from_slice(id.as_bytes());
    format!("0x{}", hex::encode(bytes))
}

#[tokio::test]
#[serial]
async fn create_anchor_is_idempotent() {
    let (pool, repo) = setup_repo().await;
    let network_id = create_network(&pool, "create-anchor").await;
    let idempotency_key = format!("anchor-idempotency-{}", Uuid::now_v7());

    let first = repo
        .create_anchor(&anchor_input(network_id, &idempotency_key))
        .await
        .expect("first create anchor");
    let second = repo
        .create_anchor(&anchor_input(network_id, &idempotency_key))
        .await
        .expect("second create anchor with same key");

    assert_eq!(first, second);
    let cnt: i64 =
        sqlx::query_scalar("SELECT COUNT(1) FROM chain_anchors WHERE idempotency_key=$1")
            .bind(idempotency_key)
            .fetch_one(&pool)
            .await
            .expect("count anchors");
    assert_eq!(cnt, 1);
}

#[tokio::test]
#[serial]
async fn lock_next_job_respects_priority() {
    let (pool, repo) = setup_repo().await;
    let network_id = create_network(&pool, "lock-job-priority").await;

    let low_priority = repo
        .create_anchor_job(&CreateAnchorJobInput {
            anchor_id: None,
            network_id,
            job_type: "anchor_license".to_string(),
            priority: 30,
            payload: json!({"name": "low"}),
            idempotency_key: format!("job-low-{}", Uuid::now_v7()),
            scheduled_at: OffsetDateTime::now_utc(),
            max_attempts: 3,
        })
        .await
        .expect("create low priority job");
    let high_priority = repo
        .create_anchor_job(&CreateAnchorJobInput {
            anchor_id: None,
            network_id,
            job_type: "anchor_license".to_string(),
            priority: 10,
            payload: json!({"name": "high"}),
            idempotency_key: format!("job-high-{}", Uuid::now_v7()),
            scheduled_at: OffsetDateTime::now_utc(),
            max_attempts: 3,
        })
        .await
        .expect("create high priority job");

    let first = repo
        .lock_next_job("worker-a", 30)
        .await
        .expect("lock next job")
        .expect("first job exists");
    let second = repo
        .lock_next_job("worker-b", 30)
        .await
        .expect("lock second job")
        .expect("second job exists");

    assert_eq!(first.id, high_priority);
    assert_eq!(second.id, low_priority);
}

#[tokio::test]
#[serial]
async fn mark_anchor_confirmed_updates_chain_fields() {
    let (pool, repo) = setup_repo().await;
    let network_id = create_network(&pool, "mark-anchor-confirmed").await;
    let anchor_id = repo
        .create_anchor(&anchor_input(
            network_id,
            &format!("anchor-confirm-{}", Uuid::now_v7()),
        ))
        .await
        .expect("create anchor");

    repo.mark_anchor_confirmed(
        anchor_id,
        "0xaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        12345,
        Some("0xbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"),
        Some(2),
        5,
    )
    .await
    .expect("mark anchor confirmed");

    let row = sqlx::query(
        r#"
        SELECT status, tx_hash, block_number, block_hash, log_index, confirmations
        FROM chain_anchors
        WHERE id = $1
        "#,
    )
    .bind(anchor_id)
    .fetch_one(&pool)
    .await
    .expect("select confirmed anchor");

    assert_eq!(row.get::<String, _>("status"), "confirmed");
    assert_eq!(row.get::<i64, _>("block_number"), 12345);
    assert_eq!(row.get::<i64, _>("log_index"), 2);
    assert_eq!(row.get::<i32, _>("confirmations"), 5);
}

#[tokio::test]
#[serial]
async fn create_transaction_enforces_nonce_uniqueness() {
    let (pool, repo) = setup_repo().await;
    let network_id = create_network(&pool, "create-tx-nonce").await;
    let from = "0x0000000000000000000000000000000000000002".to_string();

    let tx_id = repo
        .create_transaction(&CreateTransactionInput {
            network_id,
            anchor_id: None,
            job_id: None,
            from_address: from.clone(),
            to_address: "0x0000000000000000000000000000000000000003".to_string(),
            nonce: 7,
            tx_hash: unique_tx_hash(),
            method_name: "anchorLicense".to_string(),
            calldata_hash: "0xcalldata1".to_string(),
            value_wei: "0".to_string(),
        })
        .await
        .expect("create first transaction");
    assert_ne!(tx_id, Uuid::nil());

    let duplicate = repo
        .create_transaction(&CreateTransactionInput {
            network_id,
            anchor_id: None,
            job_id: None,
            from_address: from,
            to_address: "0x0000000000000000000000000000000000000004".to_string(),
            nonce: 7,
            tx_hash: unique_tx_hash(),
            method_name: "anchorLicense".to_string(),
            calldata_hash: "0xcalldata2".to_string(),
            value_wei: "0".to_string(),
        })
        .await;
    assert!(duplicate.is_err(), "duplicate nonce must fail");

    let row = repo
        .get_transaction_by_hash(
            &sqlx::query_scalar::<_, String>(
                "SELECT tx_hash FROM chain_transactions WHERE id = $1 LIMIT 1",
            )
            .bind(tx_id)
            .fetch_one(&pool)
            .await
            .expect("load tx hash"),
        )
        .await
        .expect("query transaction by hash")
        .expect("transaction exists");
    assert_eq!(row.nonce, 7);

    let cnt: i64 = sqlx::query_scalar("SELECT COUNT(1) FROM chain_transactions WHERE network_id=$1 AND from_address=$2 AND nonce=7")
        .bind(network_id)
        .bind("0x0000000000000000000000000000000000000002")
        .fetch_one(&pool)
        .await
        .expect("count nonce row");
    assert_eq!(cnt, 1);
}

#[tokio::test]
#[serial]
async fn get_chain_proof_reads_stored_record() {
    let (_pool, repo) = setup_repo().await;
    let proof_id: Uuid = sqlx::query_scalar(
        r#"
        INSERT INTO chain_proof_records (
            domain, subject_id, subject_version, proof_type, proof_hash, payload_hash,
            status, idempotency_key, created_at, updated_at
        ) VALUES (
            'license', $1, 1, 'license_issued', $2, $3,
            'pending', $4, NOW(), NOW()
        )
        RETURNING id
        "#,
    )
    .bind(Uuid::now_v7())
    .bind("0xproofhash")
    .bind("0xpayloadhash")
    .bind(format!("proof-idempotency-{}", Uuid::now_v7()))
    .fetch_one(repo.pool())
    .await
    .expect("insert proof record");

    let proof = repo
        .get_chain_proof(proof_id)
        .await
        .expect("get chain proof");
    assert_eq!(proof.id, proof_id);
    assert_eq!(proof.status, "pending");
    assert_eq!(proof.proof_type, "license_issued");
}

#[tokio::test]
#[serial]
async fn lock_next_job_is_exclusive_under_contention() {
    let (pool, repo) = setup_repo().await;
    let network_id = create_network(&pool, "lock-exclusive").await;
    let job_id = repo
        .create_anchor_job(&CreateAnchorJobInput {
            anchor_id: None,
            network_id,
            job_type: "anchor_license".to_string(),
            priority: 10,
            payload: json!({"name": "single"}),
            idempotency_key: format!("job-exclusive-{}", Uuid::now_v7()),
            scheduled_at: OffsetDateTime::now_utc(),
            max_attempts: 3,
        })
        .await
        .expect("create contention job");

    let repo_a = ChainPostgresRepository::new(pool.clone());
    let repo_b = ChainPostgresRepository::new(pool.clone());
    let t1 = tokio::spawn(async move { repo_a.lock_next_job("worker-a", 30).await });
    let t2 = tokio::spawn(async move { repo_b.lock_next_job("worker-b", 30).await });

    let r1 = t1.await.expect("join task 1").expect("task 1 lock result");
    let r2 = t2.await.expect("join task 2").expect("task 2 lock result");
    let got_1 = r1.map(|j| j.id);
    let got_2 = r2.map(|j| j.id);

    let locked_count = [got_1, got_2]
        .into_iter()
        .filter(|id| *id == Some(job_id))
        .count();
    assert_eq!(locked_count, 1, "job should be locked once");
}

#[tokio::test]
#[serial]
async fn concurrent_nonce_submit_allows_only_one_transaction() {
    let (pool, _repo) = setup_repo().await;
    let network_id = create_network(&pool, "concurrent-nonce").await;
    let from = "0x00000000000000000000000000000000000000aa".to_string();
    let barrier = Arc::new(Barrier::new(2));
    let repo_a = ChainPostgresRepository::new(pool.clone());
    let repo_b = ChainPostgresRepository::new(pool.clone());

    let b1 = barrier.clone();
    let from_a = from.clone();
    let t1 = tokio::spawn(async move {
        b1.wait().await;
        repo_a
            .create_transaction(&CreateTransactionInput {
                network_id,
                anchor_id: None,
                job_id: None,
                from_address: from_a,
                to_address: "0x0000000000000000000000000000000000000003".to_string(),
                nonce: 101,
                tx_hash: unique_tx_hash(),
                method_name: "anchorLicense".to_string(),
                calldata_hash: "0xcalldata-a".to_string(),
                value_wei: "0".to_string(),
            })
            .await
    });
    let b2 = barrier.clone();
    let from_b = from.clone();
    let t2 = tokio::spawn(async move {
        b2.wait().await;
        repo_b
            .create_transaction(&CreateTransactionInput {
                network_id,
                anchor_id: None,
                job_id: None,
                from_address: from_b,
                to_address: "0x0000000000000000000000000000000000000004".to_string(),
                nonce: 101,
                tx_hash: unique_tx_hash(),
                method_name: "anchorLicense".to_string(),
                calldata_hash: "0xcalldata-b".to_string(),
                value_wei: "0".to_string(),
            })
            .await
    });

    let r1 = t1.await.expect("join tx task 1");
    let r2 = t2.await.expect("join tx task 2");
    let success_count = [r1.as_ref().ok(), r2.as_ref().ok()]
        .into_iter()
        .flatten()
        .count();
    let error_count = [r1.as_ref().err(), r2.as_ref().err()]
        .into_iter()
        .flatten()
        .count();
    assert_eq!(success_count, 1, "exactly one tx insert should succeed");
    assert_eq!(error_count, 1, "exactly one tx insert should fail");

    let cnt: i64 = sqlx::query_scalar(
        "SELECT COUNT(1) FROM chain_transactions WHERE network_id=$1 AND from_address=$2 AND nonce=$3",
    )
    .bind(network_id)
    .bind(from)
    .bind(101_i64)
    .fetch_one(&pool)
    .await
    .expect("count concurrent nonce rows");
    assert_eq!(cnt, 1, "only one row must exist for the nonce");
}

#[tokio::test]
#[serial]
async fn mark_proof_reorged_updates_proof_and_status_event() {
    let (pool, repo) = setup_repo().await;
    let proof_id: Uuid = sqlx::query_scalar(
        r#"
        INSERT INTO chain_proof_records (
            domain, subject_id, subject_version, proof_type, proof_hash, payload_hash,
            status, idempotency_key, created_at, updated_at
        ) VALUES (
            'license', $1, 1, 'license_issued', $2, $3,
            'confirmed', $4, NOW(), NOW()
        )
        RETURNING id
        "#,
    )
    .bind(Uuid::now_v7())
    .bind("0xproof-reorged")
    .bind("0xpayload-reorged")
    .bind(format!("proof-reorged-{}", Uuid::now_v7()))
    .fetch_one(&pool)
    .await
    .expect("insert proof");

    repo.mark_proof_reorged(
        proof_id,
        "chain_reorg_detected",
        Some("block reorg invalidated anchor confirmation"),
    )
    .await
    .expect("mark proof reorged");

    let row = sqlx::query(
        "SELECT status, error_code, error_message FROM chain_proof_records WHERE id = $1",
    )
    .bind(proof_id)
    .fetch_one(&pool)
    .await
    .expect("select proof row");
    assert_eq!(row.get::<String, _>("status"), "reorged");
    assert_eq!(row.get::<String, _>("error_code"), "chain_reorg_detected");
    assert!(
        row.get::<String, _>("error_message")
            .contains("invalidated anchor confirmation")
    );

    let evt = sqlx::query(
        r#"
        SELECT from_status, to_status, reason
        FROM chain_proof_status_events
        WHERE proof_id = $1
        ORDER BY created_at DESC
        LIMIT 1
        "#,
    )
    .bind(proof_id)
    .fetch_one(&pool)
    .await
    .expect("select proof status event");
    assert_eq!(evt.get::<String, _>("from_status"), "confirmed");
    assert_eq!(evt.get::<String, _>("to_status"), "reorged");
    assert_eq!(evt.get::<String, _>("reason"), "chain_reorg_detected");
}

#[tokio::test]
#[serial]
async fn mark_proof_superseded_updates_proof_and_status_event() {
    let (pool, repo) = setup_repo().await;
    let proof_id: Uuid = sqlx::query_scalar(
        r#"
        INSERT INTO chain_proof_records (
            domain, subject_id, subject_version, proof_type, proof_hash, payload_hash,
            status, idempotency_key, created_at, updated_at
        ) VALUES (
            'license', $1, 1, 'license_issued', $2, $3,
            'confirmed', $4, NOW(), NOW()
        )
        RETURNING id
        "#,
    )
    .bind(Uuid::now_v7())
    .bind("0xproof-superseded")
    .bind("0xpayload-superseded")
    .bind(format!("proof-superseded-{}", Uuid::now_v7()))
    .fetch_one(&pool)
    .await
    .expect("insert proof");

    repo.mark_proof_superseded(
        proof_id,
        "newer_proof_confirmed",
        Some("superseded by latest canonical chain proof"),
    )
    .await
    .expect("mark proof superseded");

    let row = sqlx::query("SELECT status FROM chain_proof_records WHERE id = $1")
        .bind(proof_id)
        .fetch_one(&pool)
        .await
        .expect("select proof row");
    assert_eq!(row.get::<String, _>("status"), "superseded");

    let evt = sqlx::query(
        r#"
        SELECT from_status, to_status, reason
        FROM chain_proof_status_events
        WHERE proof_id = $1
        ORDER BY created_at DESC
        LIMIT 1
        "#,
    )
    .bind(proof_id)
    .fetch_one(&pool)
    .await
    .expect("select proof status event");
    assert_eq!(evt.get::<String, _>("from_status"), "confirmed");
    assert_eq!(evt.get::<String, _>("to_status"), "superseded");
    assert_eq!(evt.get::<String, _>("reason"), "newer_proof_confirmed");
}
