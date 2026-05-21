use std::time::Duration;

use infra_config::AppConfig;
use infra_db::{connect_database, run_migrations};
use infra_nats::NatsRuntime;
use infra_redis::connect_redis;
use serial_test::serial;
use sqlx::Row;
use tokio::sync::watch;
use worker_chain::run_chain_worker_until_shutdown;

async fn preflight() -> Result<(AppConfig, sqlx::PgPool), String> {
    let cfg = AppConfig::load().map_err(|e| format!("config load failed: {e}"))?;
    let db = connect_database(&cfg.database)
        .await
        .map_err(|e| format!("db connect failed: {e}"))?;
    run_migrations(&db.orm)
        .await
        .map_err(|e| format!("migrations failed: {e}"))?;
    let pool = db
        .sqlx
        .ok_or_else(|| "sqlx pool disabled in database config".to_string())?;
    NatsRuntime::connect(&cfg.nats.url)
        .await
        .map_err(|e| format!("nats unavailable: {e}"))?;
    connect_redis(&cfg.redis)
        .await
        .map_err(|e| format!("redis unavailable: {e}"))?;
    Ok((cfg, pool))
}

fn strict_mode_enabled() -> bool {
    std::env::var("WORKER_CHAIN_IT_STRICT")
        .ok()
        .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
        .unwrap_or(true)
}

async fn preflight_or_skip() -> Option<(AppConfig, sqlx::PgPool)> {
    match preflight().await {
        Ok(v) => Some(v),
        Err(err) if strict_mode_enabled() => {
            panic!("worker-chain integration preflight failed: {err}")
        }
        Err(err) => {
            eprintln!("skip worker-chain integration (strict=0): {err}");
            None
        }
    }
}

#[tokio::test]
#[serial]
async fn runner_starts_and_stops_without_panic() {
    let Some((cfg, _pool)) = preflight_or_skip().await else {
        return;
    };

    // SAFETY: serial test, env mutation scoped to this test process.
    unsafe { std::env::set_var("CHAIN_WORKER_ROLE", "all") };
    // SAFETY: serial test, env mutation scoped to this test process.
    unsafe { std::env::remove_var("CHAIN_WORKER_CONSUMER") };

    let (shutdown_tx, shutdown_rx) = watch::channel(false);
    let handle = tokio::spawn(run_chain_worker_until_shutdown(cfg, shutdown_rx));

    tokio::time::sleep(Duration::from_secs(2)).await;
    let _ = shutdown_tx.send(true);

    let result = tokio::time::timeout(Duration::from_secs(30), handle)
        .await
        .expect("worker should stop in 30s")
        .expect("join worker task");
    assert!(result.is_ok(), "worker should stop cleanly: {result:?}");
}

#[tokio::test]
#[serial]
async fn maintenance_role_emits_tick_events() {
    let Some((cfg, pool)) = preflight_or_skip().await else {
        return;
    };

    sqlx::query(
        r#"
        DELETE FROM outbox_events
        WHERE event_type IN ('chain.receipt.poll.tick.v1', 'chain.automation.execute.tick.v1')
        "#,
    )
    .execute(&pool)
    .await
    .expect("cleanup tick outbox");

    // SAFETY: serial test, env mutation scoped to this test process.
    unsafe { std::env::set_var("CHAIN_WORKER_ROLE", "maintenance") };
    // SAFETY: serial test, env mutation scoped to this test process.
    unsafe { std::env::remove_var("CHAIN_WORKER_CONSUMER") };

    let (shutdown_tx, shutdown_rx) = watch::channel(false);
    let handle = tokio::spawn(run_chain_worker_until_shutdown(cfg.clone(), shutdown_rx));
    tokio::time::sleep(Duration::from_secs(3)).await;
    let _ = shutdown_tx.send(true);

    let result = tokio::time::timeout(Duration::from_secs(30), handle)
        .await
        .expect("maintenance worker should stop in 30s")
        .expect("join maintenance worker");
    assert!(result.is_ok(), "maintenance worker should stop cleanly");

    let row = sqlx::query(
        r#"
        SELECT
          COALESCE(SUM(CASE WHEN event_type = 'chain.receipt.poll.tick.v1' THEN 1 ELSE 0 END), 0) AS receipt_ticks,
          COALESCE(SUM(CASE WHEN event_type = 'chain.automation.execute.tick.v1' THEN 1 ELSE 0 END), 0) AS automation_ticks
        FROM outbox_events
        WHERE event_type IN ('chain.receipt.poll.tick.v1', 'chain.automation.execute.tick.v1')
          AND subject LIKE $1
        "#,
    )
    .bind(format!("hermes.{}.chain.%", cfg.nats.environment))
    .fetch_one(&pool)
    .await
    .expect("count tick events");

    let receipt_ticks: i64 = row.get("receipt_ticks");
    let automation_ticks: i64 = row.get("automation_ticks");
    assert!(receipt_ticks > 0, "receipt tick events must be emitted");
    assert!(
        automation_ticks > 0,
        "automation tick events must be emitted"
    );
}
