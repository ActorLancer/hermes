use std::{sync::Arc, time::Duration};

use anyhow::Context;
use app_worker::{
    ConsumerRuntimeConfig, HandlerRegistry, JS_ADVISORY_SUBJECT, OutboxRelayConfig, WorkerMetrics,
    run_consumer_loop_once, run_dlq_watcher_once, run_relay_loop_once,
};
use infra_config::AppConfig;
use infra_db::connect_database;
use infra_nats::{ConsumerSpec, JetStreamAdmin, NatsRuntime, StreamSpec};
use infra_outbox_pg::PgOutboxRepository;
use infra_redis::connect_redis;
use tokio::{sync::watch, time};
use tracing::{error, info};
use uuid::Uuid;
use worker_main::chain::{
    ChainAnchorJobCreatorHandler, ChainAutomationExecutorHandler, ChainAutomationSchedulerHandler,
    ChainEventIndexerHandler, ChainHandlerServices, ChainReceiptPollerHandler,
    ChainTransactionSubmitterHandler, LicenseChainSyncHandler, MerkleBatchBuilderHandler,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ChainWorkerRole {
    Relay,
    Consumer,
    Maintenance,
    Dlq,
    All,
}

impl ChainWorkerRole {
    fn includes_relay(self) -> bool {
        matches!(self, Self::Relay | Self::All)
    }
    fn includes_consumer(self) -> bool {
        matches!(self, Self::Consumer | Self::All)
    }
    fn includes_maintenance(self) -> bool {
        matches!(self, Self::Maintenance | Self::All)
    }
    fn includes_dlq(self) -> bool {
        matches!(self, Self::Dlq | Self::All)
    }
}

fn parse_role(value: Option<String>) -> ChainWorkerRole {
    match value
        .unwrap_or_else(|| "all".to_string())
        .to_ascii_lowercase()
        .as_str()
    {
        "relay" => ChainWorkerRole::Relay,
        "consumer" => ChainWorkerRole::Consumer,
        "maintenance" => ChainWorkerRole::Maintenance,
        "dlq" => ChainWorkerRole::Dlq,
        _ => ChainWorkerRole::All,
    }
}

pub async fn run_chain_worker(config: AppConfig) -> anyhow::Result<()> {
    let (shutdown_tx, shutdown_rx) = watch::channel(false);
    let signal_shutdown_tx = shutdown_tx.clone();
    let signal_task = tokio::spawn(async move {
        let reason = shutdown_signal().await;
        info!(reason=%reason, "worker-chain shutdown signal received");
        let _ = signal_shutdown_tx.send(true);
    });

    let result = run_chain_worker_until_shutdown(config, shutdown_rx).await;
    let _ = shutdown_tx.send(true);
    signal_task.abort();
    result
}

pub async fn run_chain_worker_until_shutdown(
    config: AppConfig,
    shutdown_rx: watch::Receiver<bool>,
) -> anyhow::Result<()> {
    let role = parse_role(std::env::var("CHAIN_WORKER_ROLE").ok());
    let consumer_name = std::env::var("CHAIN_WORKER_CONSUMER")
        .ok()
        .filter(|value| !value.trim().is_empty());

    let db = connect_database(&config.database)
        .await
        .context("chain worker connect db failed")?;
    let pool = db
        .sqlx
        .clone()
        .context("chain worker requires database.enable_sqlx_pool=true")?;

    let nats = NatsRuntime::connect(&config.nats.url)
        .await
        .context("chain worker connect nats failed")?;
    let env = config.nats.environment.clone();
    let events_stream_name = config.nats.stream_events.clone();
    let dlq_stream_name = config.nats.stream_dlq.clone();

    let admin = JetStreamAdmin::new(nats.clone());
    admin
        .init(
            StreamSpec {
                name: events_stream_name.clone(),
                subjects: default_event_subjects(&env),
                max_age: Duration::from_secs(7 * 24 * 3600),
                duplicate_window: Duration::from_secs(600),
            },
            StreamSpec {
                name: dlq_stream_name.clone(),
                subjects: vec![format!("hermes.{env}.dlq.>")],
                max_age: Duration::from_secs(30 * 24 * 3600),
                duplicate_window: Duration::from_secs(600),
            },
            &default_chain_consumers(&env, &events_stream_name),
        )
        .await
        .context("chain worker init jetstream failed")?;

    let redis = connect_redis(&config.redis)
        .await
        .context("chain worker redis init failed")?
        .map(Arc::new);
    let chain_services = ChainHandlerServices::new(
        pool.clone(),
        redis,
        env.clone(),
        config.chain_anchor.clone(),
        config.chain_contracts.clone(),
    )
    .map_err(anyhow::Error::msg)?;

    let mut registry = HandlerRegistry::default();
    registry
        .register(Arc::new(ChainAnchorJobCreatorHandler::new(
            chain_services.clone(),
        )))
        .map_err(anyhow::Error::msg)?;
    registry
        .register(Arc::new(ChainTransactionSubmitterHandler::new(
            chain_services.clone(),
        )))
        .map_err(anyhow::Error::msg)?;
    registry
        .register(Arc::new(ChainReceiptPollerHandler::new(
            chain_services.clone(),
        )))
        .map_err(anyhow::Error::msg)?;
    registry
        .register(Arc::new(LicenseChainSyncHandler::new(
            chain_services.clone(),
        )))
        .map_err(anyhow::Error::msg)?;
    registry
        .register(Arc::new(ChainEventIndexerHandler::new(
            chain_services.clone(),
        )))
        .map_err(anyhow::Error::msg)?;
    registry
        .register(Arc::new(MerkleBatchBuilderHandler::new(
            chain_services.clone(),
        )))
        .map_err(anyhow::Error::msg)?;
    registry
        .register(Arc::new(ChainAutomationSchedulerHandler::new(
            chain_services.clone(),
        )))
        .map_err(anyhow::Error::msg)?;
    registry
        .register(Arc::new(ChainAutomationExecutorHandler::new(
            chain_services.clone(),
        )))
        .map_err(anyhow::Error::msg)?;

    let consumer_names = select_consumer_names(role, consumer_name, &env, &events_stream_name);
    let consumer_configs: Vec<ConsumerRuntimeConfig> = consumer_names
        .iter()
        .map(|consumer| ConsumerRuntimeConfig {
            stream_name: events_stream_name.clone(),
            consumer_name: consumer.clone(),
            max_messages: config.worker.batch_size as usize,
        })
        .collect();

    let relay_repo = PgOutboxRepository::new(pool.clone());
    let relay_cfg = OutboxRelayConfig {
        batch_size: config.outbox_relay.batch_size as i64,
        worker_id: format!("{}-relay", config.chain_anchor.worker_id_prefix),
        max_attempts: config.outbox_relay.max_attempts,
    };
    let metrics = Arc::new(WorkerMetrics::default());

    let mut dlq_sub = if role.includes_dlq() && config.dlq_watcher.enabled {
        Some(
            nats.client
                .subscribe(JS_ADVISORY_SUBJECT)
                .await
                .context("chain worker subscribe dlq advisory failed")?,
        )
    } else {
        None
    };

    let mut maintenance_handles = Vec::new();
    if role.includes_maintenance() && config.chain_anchor.enabled {
        maintenance_handles.push(tokio::spawn(run_chain_receipt_poll_tick_scheduler(
            pool.clone(),
            env.clone(),
            (config.chain_anchor.receipt_poll_interval_seconds * 1000).max(1000),
            shutdown_rx.clone(),
        )));
        maintenance_handles.push(tokio::spawn(run_chain_automation_tick_scheduler(
            pool.clone(),
            env.clone(),
            config.chain_anchor.poll_interval_ms.max(1000),
            shutdown_rx.clone(),
        )));
    }

    let mut shutdown_rx_loop = shutdown_rx.clone();
    loop {
        if *shutdown_rx_loop.borrow() {
            info!("worker-chain loop stopping due to shutdown request");
            break;
        }

        if role.includes_relay()
            && config.outbox_relay.enabled
            && let Err(e) = run_relay_loop_once(&relay_repo, &nats, &metrics, &relay_cfg).await
        {
            error!(error=%e, "worker-chain relay loop failed");
        }

        if role.includes_consumer() && config.worker.enabled {
            for consumer_cfg in &consumer_configs {
                if let Err(e) =
                    run_consumer_loop_once(&pool, &nats, &registry, &metrics, consumer_cfg).await
                {
                    error!(
                        error=%e,
                        consumer=%consumer_cfg.consumer_name,
                        "worker-chain consumer loop failed"
                    );
                }
            }
        }

        if let Some(sub) = dlq_sub.as_mut()
            && let Err(e) = run_dlq_watcher_once(&pool, &nats, &env, sub, 500).await
        {
            error!(error=%e, "worker-chain dlq watcher loop failed");
        }

        tokio::select! {
            _ = time::sleep(Duration::from_millis(config.outbox_relay.poll_interval_ms.max(100))) => {}
            changed = shutdown_rx_loop.changed() => {
                if changed.is_err() || *shutdown_rx_loop.borrow() {
                    info!("worker-chain loop stopping due to shutdown channel close");
                    break;
                }
            }
        }
    }

    for handle in maintenance_handles {
        if let Err(e) = handle.await {
            error!(error=?e, "worker-chain maintenance scheduler join failed");
        }
    }
    Ok(())
}

fn default_event_subjects(env: &str) -> Vec<String> {
    vec![
        format!("hermes.{env}.email.>"),
        format!("hermes.{env}.asset.review.>"),
        format!("hermes.{env}.asset.version.>"),
        format!("hermes.{env}.audit.>"),
        format!("hermes.{env}.chain.>"),
        format!("hermes.{env}.download.>"),
        format!("hermes.{env}.usage.>"),
        format!("hermes.{env}.quality.>"),
        format!("hermes.{env}.file.>"),
        format!("hermes.{env}.authz.>"),
        format!("hermes.{env}.order.>"),
        format!("hermes.{env}.payment.>"),
        format!("hermes.{env}.license.>"),
        format!("hermes.{env}.access_grant.>"),
        format!("hermes.{env}.license_token.>"),
        format!("hermes.{env}.gateway.>"),
    ]
}

fn default_chain_consumers(env: &str, stream: &str) -> Vec<ConsumerSpec> {
    vec![
        ConsumerSpec {
            stream: stream.to_string(),
            durable_name: "chain-runtime-asset-version-worker".to_string(),
            filter_subject: format!("hermes.{env}.asset.version.>"),
            max_deliver: 8,
            ack_wait: Duration::from_secs(120),
        },
        ConsumerSpec {
            stream: stream.to_string(),
            durable_name: "chain-runtime-quality-worker".to_string(),
            filter_subject: format!("hermes.{env}.quality.>"),
            max_deliver: 8,
            ack_wait: Duration::from_secs(120),
        },
        ConsumerSpec {
            stream: stream.to_string(),
            durable_name: "chain-runtime-license-worker".to_string(),
            filter_subject: format!("hermes.{env}.license.>"),
            max_deliver: 8,
            ack_wait: Duration::from_secs(120),
        },
        ConsumerSpec {
            stream: stream.to_string(),
            durable_name: "chain-runtime-access-grant-worker".to_string(),
            filter_subject: format!("hermes.{env}.access_grant.>"),
            max_deliver: 8,
            ack_wait: Duration::from_secs(120),
        },
        ConsumerSpec {
            stream: stream.to_string(),
            durable_name: "chain-runtime-download-worker".to_string(),
            filter_subject: format!("hermes.{env}.download.>"),
            max_deliver: 8,
            ack_wait: Duration::from_secs(120),
        },
        ConsumerSpec {
            stream: stream.to_string(),
            durable_name: "chain-runtime-usage-worker".to_string(),
            filter_subject: format!("hermes.{env}.usage.>"),
            max_deliver: 8,
            ack_wait: Duration::from_secs(120),
        },
        ConsumerSpec {
            stream: stream.to_string(),
            durable_name: "chain-runtime-payment-worker".to_string(),
            filter_subject: format!("hermes.{env}.payment.>"),
            max_deliver: 8,
            ack_wait: Duration::from_secs(120),
        },
        ConsumerSpec {
            stream: stream.to_string(),
            durable_name: "chain-runtime-audit-worker".to_string(),
            filter_subject: format!("hermes.{env}.audit.>"),
            max_deliver: 8,
            ack_wait: Duration::from_secs(120),
        },
        ConsumerSpec {
            stream: stream.to_string(),
            durable_name: "chain-runtime-chain-events-worker".to_string(),
            filter_subject: format!("hermes.{env}.chain.>"),
            max_deliver: 8,
            ack_wait: Duration::from_secs(120),
        },
    ]
}

fn select_consumer_names(
    role: ChainWorkerRole,
    consumer_name: Option<String>,
    env: &str,
    stream: &str,
) -> Vec<String> {
    if !role.includes_consumer() {
        return Vec::new();
    }
    if let Some(name) = consumer_name {
        return vec![name];
    }
    default_chain_consumers(env, stream)
        .into_iter()
        .map(|c| c.durable_name)
        .collect()
}

async fn run_chain_receipt_poll_tick_scheduler(
    pool: sqlx::PgPool,
    env: String,
    interval_ms: u64,
    mut shutdown_rx: watch::Receiver<bool>,
) {
    let mut ticker = time::interval(Duration::from_millis(interval_ms.max(1)));
    ticker.set_missed_tick_behavior(time::MissedTickBehavior::Skip);
    loop {
        tokio::select! {
            _ = ticker.tick() => {
                if let Err(e) = insert_system_outbox_event(
                    &pool,
                    &env,
                    "chain.receipt.poll.tick.v1",
                    "chain_scheduler",
                    None,
                    serde_json::json!({}),
                ).await {
                    error!(error=?e, "worker-chain receipt poll tick iteration failed");
                }
            }
            changed = shutdown_rx.changed() => {
                if changed.is_err() || *shutdown_rx.borrow() {
                    info!("worker-chain receipt poll tick scheduler stopping");
                    break;
                }
            }
        }
    }
}

async fn run_chain_automation_tick_scheduler(
    pool: sqlx::PgPool,
    env: String,
    interval_ms: u64,
    mut shutdown_rx: watch::Receiver<bool>,
) {
    let mut ticker = time::interval(Duration::from_millis(interval_ms.max(1)));
    ticker.set_missed_tick_behavior(time::MissedTickBehavior::Skip);
    loop {
        tokio::select! {
            _ = ticker.tick() => {
                if let Err(e) = insert_system_outbox_event(
                    &pool,
                    &env,
                    "chain.automation.execute.tick.v1",
                    "chain_scheduler",
                    None,
                    serde_json::json!({}),
                ).await {
                    error!(error=?e, "worker-chain automation tick iteration failed");
                }
            }
            changed = shutdown_rx.changed() => {
                if changed.is_err() || *shutdown_rx.borrow() {
                    info!("worker-chain automation tick scheduler stopping");
                    break;
                }
            }
        }
    }
}

async fn insert_system_outbox_event(
    pool: &sqlx::PgPool,
    env: &str,
    event_type: &str,
    aggregate_type: &str,
    aggregate_id: Option<Uuid>,
    payload: serde_json::Value,
) -> anyhow::Result<()> {
    let subject = format!("hermes.{env}.{event_type}");
    sqlx::query(
        r#"
        INSERT INTO outbox_events (
            id, event_type, event_version, subject,
            aggregate_type, aggregate_id,
            actor_user_id, payload, metadata,
            status, max_attempts, attempts,
            next_attempt_at, occurred_at,
            created_at, updated_at
        ) VALUES (
            $1,$2,1,$3,
            $4,$5,
            NULL,$6,'{}'::jsonb,
            'pending',10,0,
            NOW(),NOW(),
            NOW(),NOW()
        )
        "#,
    )
    .bind(Uuid::now_v7())
    .bind(event_type)
    .bind(subject)
    .bind(aggregate_type)
    .bind(aggregate_id)
    .bind(payload)
    .execute(pool)
    .await?;
    Ok(())
}

async fn shutdown_signal() -> &'static str {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        let mut term = signal(SignalKind::terminate()).expect("signal install");
        tokio::select! {
            _ = tokio::signal::ctrl_c() => "ctrl_c",
            _ = term.recv() => "sigterm",
        }
    }
    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
        "ctrl_c"
    }
}

#[cfg(test)]
mod tests {
    use super::{ChainWorkerRole, parse_role, select_consumer_names};

    #[test]
    fn parse_role_defaults_to_all() {
        assert_eq!(parse_role(None), ChainWorkerRole::All);
    }

    #[test]
    fn parse_role_maps_known_values() {
        assert_eq!(
            parse_role(Some("maintenance".to_string())),
            ChainWorkerRole::Maintenance
        );
        assert_eq!(parse_role(Some("dlq".to_string())), ChainWorkerRole::Dlq);
    }

    #[test]
    fn select_consumer_names_includes_chain_runtime_durables() {
        let selected = select_consumer_names(ChainWorkerRole::Consumer, None, "local", "events");
        assert!(selected.contains(&"chain-runtime-chain-events-worker".to_string()));
        assert!(selected.contains(&"chain-runtime-asset-version-worker".to_string()));
    }
}
