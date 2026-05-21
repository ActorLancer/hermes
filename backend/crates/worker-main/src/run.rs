// Phase-4 optimization note:
// Current implementation uses polling; future rollout can add push-triggered
// relay via Postgres LISTEN/NOTIFY while keeping timeout polling as fallback.
//
// 下面是技术实现参考方案：
// 推送方案是用 Postgres `LISTEN/NOTIFY`：
//  1. 插入时发 NOTIFY**（应用层或 PG 触发器）：
//     -- 在插入 outbox_events 的同一个事务中
//        SELECT pg_notify('outbox_channel', id::text);
//     或者用触发器自动做：
//       CREATE OR REPLACE FUNCTION notify_outbox() RETURNS TRIGGER AS $$
//       BEGIN
//         PERFORM pg_notify('outbox_channel', NEW.id::text);
//         RETURN NEW;
//       END;
//       $$ LANGUAGE plpgsql;
//
//       CREATE TRIGGER trg_outbox_notify
//       AFTER INSERT ON outbox_events
//       FOR EACH ROW EXECUTE FUNCTION notify_outbox();
//  2. Relay 侧 LISTEN + tokio 通道
//       // 在 run_embedded 启动时，新建一个 tokio::sync::mpsc
//       let (tx, mut rx) = tokio::sync::mpsc::channel::<()>(32);
//
//       // 任务 1：LISTEN 循环
//       tokio::spawn(async move {
//           let mut listener = sqlx::PgListener::connect(&pool).await?;
//           listener.listen("outbox_channel").await?;
//           loop {
//               listener.recv().await?;    // 阻塞直到有 NOTIFY
//               tx.send(()).await.ok();
//           }
//       });
//
//       // 任务 2：主循环改为等 rx 信号 + 超时保底
//       loop {
//           tokio::select! {
//               Some(_) = rx.recv() => { /* 有事件，立即 relay */ }
//               _ = tokio::time::sleep(Duration::from_millis(1000)) => { /* 超时保底 */ }
//           }
//           run_relay_loop_once(&relay_repo, ...).await?;
//       }

use std::{net::SocketAddr, sync::Arc, time::Duration};

use crate::{
    access_events_handler::AccessEventsHandler,
    assets_handler::{DataAssetFileUploadedHandler, PiiRuntime},
    audit_handler::AuditAppendHandler,
    authz_handler::AuthzCacheInvalidationHandler,
    chain::{
        ChainAnchorJobCreatorHandler, ChainAutomationExecutorHandler,
        ChainAutomationSchedulerHandler, ChainEventIndexerHandler, ChainHandlerServices,
        ChainReceiptPollerHandler, ChainTransactionSubmitterHandler, LicenseChainSyncHandler,
        MerkleBatchBuilderHandler,
    },
    license_handler::LicenseIssuerHandler,
    metering::{MeteringEvent, MeteringExporter, NoopMeteringExporter, OpenMeterExporter},
    quota_reconcile::run_quota_reconcile_scheduler,
    review_notification_handler::{
        EmailOutboxDispatcher, EmailSendRequestedHandler, ReviewNotificationHandler,
    },
};
use anyhow::Context;
use app_assets::ObjectStorage;
use app_auth::Mailer;
use app_license::LicenseService;
use app_payment::PaymentService;
use app_worker::{
    ConsumerRuntimeConfig, FileScanRequestedHandler, HandlerRegistry, JS_ADVISORY_SUBJECT,
    OutboxRelayConfig, QualityProfileRequestedHandler, WorkerMetrics, run_consumer_loop_once,
    run_dlq_watcher_once, run_relay_loop_once,
};
use axum::{Json, Router, routing::get};
use futures_util::future::join_all;
use infra_authz_redis::RedisAuthzCache;
use infra_config::{AppConfig, WorkerMaintenanceTaskConfig};
use infra_db::connect_database;
use infra_lakehouse::{
    ClickHouseQueryEngine, IcebergRegistrar, LakekeeperIcebergRegistrar, NoopIcebergRegistrar,
};
use infra_mail::MailServiceManager;
use infra_nats::{ConsumerSpec, JetStreamAdmin, NatsRuntime, StreamSpec};
use infra_outbox_pg::PgOutboxRepository;
use infra_pii::{
    PiiConfig as DetectorPiiConfig, PiiDetector, PiiMode as DetectorPiiMode, PresidioClient,
    RegexPiiDetector,
};
use infra_redis::connect_redis;
use infra_storage::S3ObjectStorage;
use secrecy::ExposeSecret;
use serde_json::json;
use sqlx::Row;
use tokio::{net::TcpListener, sync::watch, time};
use tracing::{error, info, warn};
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkerRole {
    Relay,
    Consumer,
    Maintenance,
    Dlq,
    All,
}

impl WorkerRole {
    pub fn includes_relay(self) -> bool {
        matches!(self, Self::Relay | Self::All)
    }
    pub fn includes_consumer(self) -> bool {
        matches!(self, Self::Consumer | Self::All)
    }
    pub fn includes_maintenance(self) -> bool {
        matches!(self, Self::Maintenance | Self::All)
    }
    pub fn includes_dlq(self) -> bool {
        matches!(self, Self::Dlq | Self::All)
    }
}

#[derive(Clone)]
struct HealthState {
    metrics: Arc<WorkerMetrics>,
    pool: sqlx::PgPool,
    nats: NatsRuntime,
    events_stream: String,
    dlq_stream: String,
    consumers: Arc<Vec<String>>,
}

pub async fn run(
    config: AppConfig,
    role: WorkerRole,
    consumer_name: Option<String>,
) -> anyhow::Result<()> {
    run_embedded(config, role, consumer_name).await
}

pub async fn run_embedded(
    config: AppConfig,
    role: WorkerRole,
    consumer_name: Option<String>,
) -> anyhow::Result<()> {
    let (shutdown_tx, shutdown_rx) = watch::channel(false);
    let signal_shutdown_tx = shutdown_tx.clone();
    let signal_task = tokio::spawn(async move {
        let reason = shutdown_signal().await;
        info!(reason=%reason, "worker shutdown signal received");
        let _ = signal_shutdown_tx.send(true);
    });

    let db = connect_database(&config.database)
        .await
        .context("worker connect db failed")?;
    let pool = db
        .sqlx
        .clone()
        .context("worker requires database.enable_sqlx_pool=true")?;

    let nats = NatsRuntime::connect(&config.nats.url)
        .await
        .context("worker connect nats failed")?;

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
            &default_consumers(&env, &events_stream_name),
        )
        .await
        .context("worker init jetstream failed")?;

    let repo = PgOutboxRepository::new(pool.clone());
    let metrics = Arc::new(WorkerMetrics::default());
    let storage: Arc<dyn ObjectStorage> = Arc::new(
        S3ObjectStorage::from_config(&config)
            .await
            .context("worker init storage adapter failed")?,
    );
    let iceberg: Arc<dyn IcebergRegistrar> = if config.lakehouse.enabled {
        Arc::new(LakekeeperIcebergRegistrar::new(
            config.lakehouse.lakekeeper_catalog_url.clone(),
            config.lakehouse.warehouse_name.clone(),
            config.lakehouse.clickhouse_database.clone(),
        ))
    } else {
        Arc::new(NoopIcebergRegistrar {
            catalog_name: config.lakehouse.catalog_name.clone(),
            warehouse_name: config.lakehouse.warehouse_name.clone(),
            clickhouse_database: config.lakehouse.clickhouse_database.clone(),
        })
    };
    let query_engine = Arc::new(
        ClickHouseQueryEngine::new(
            &config.lakehouse.clickhouse_url,
            &config.lakehouse.clickhouse_database,
            &config.lakehouse.clickhouse_user,
            config.lakehouse.clickhouse_password.expose_secret(),
            &config.storage.s3.endpoint,
            &config.storage.s3.access_key,
            config.storage.s3.secret_key.expose_secret(),
        )
        .with_experimental(),
    );
    let pii_cfg = DetectorPiiConfig {
        enabled: config.pii.enabled,
        mode: match config.pii.mode {
            infra_config::PiiMode::MarkOnly => DetectorPiiMode::MarkOnly,
            infra_config::PiiMode::MaskPreview => DetectorPiiMode::MaskPreview,
            infra_config::PiiMode::BlockHighRisk => DetectorPiiMode::BlockHighRisk,
        },
        provider: config.pii.provider.clone(),
        analyzer_url: config.pii.analyzer_url.clone(),
        anonymizer_url: config.pii.anonymizer_url.clone(),
        language: config.pii.language.clone(),
        min_confidence: config.pii.min_confidence,
        supported_entities: config.pii.supported_entities.clone(),
        high_risk_entities: config.pii.high_risk_entities.clone(),
    };
    let pii_detector: Arc<dyn PiiDetector> = if pii_cfg.provider.eq_ignore_ascii_case("presidio") {
        Arc::new(PresidioClient::new(&pii_cfg))
    } else {
        Arc::new(RegexPiiDetector::new(pii_cfg.high_risk_entities.clone()))
    };

    let mailer = MailServiceManager::new(config.mail.clone())
        .context("worker mail service manager init failed")?;
    mailer
        .health_check()
        .await
        .context("worker mail health check failed")?;

    let mut registry = build_handler_registry_state(
        pool.clone(),
        env.clone(),
        config.license.clone(),
        config.gateway.clone(),
        config.chain_anchor.clone(),
        config.chain_contracts.clone(),
        storage,
        iceberg,
        query_engine,
        PiiRuntime {
            detector: pii_detector,
            enabled: pii_cfg.enabled,
            mode: pii_cfg.mode,
        },
        config.lakehouse.staging_bucket.clone(),
        Arc::new(mailer) as Arc<dyn Mailer>,
        connect_redis(&config.redis)
            .await
            .context("worker redis init failed")?
            .map(Arc::new),
    )?;

    if let Some(redis) = &registry.redis_state {
        let authz_cache = Arc::new(RedisAuthzCache::new((**redis).clone(), env.clone()));
        registry
            .register(Arc::new(AuthzCacheInvalidationHandler::new(authz_cache)))
            .map_err(anyhow::Error::msg)?;
    }

    let consumer_names = select_consumer_names(role, consumer_name, &env, &events_stream_name);

    let health_state = HealthState {
        metrics: metrics.clone(),
        pool: pool.clone(),
        nats: nats.clone(),
        events_stream: events_stream_name.clone(),
        dlq_stream: dlq_stream_name.clone(),
        consumers: Arc::new(consumer_names.clone()),
    };

    let mut health_server_handle = None;
    if config.worker.health_enabled {
        let addr: SocketAddr = config
            .worker
            .health_addr
            .parse()
            .context("invalid worker health addr")?;
        let app = Router::new()
            .route("/healthz", get(healthz))
            .route("/readyz", get(readyz))
            .route("/metrics", get(metrics_handler))
            .with_state(health_state);
        let mut health_shutdown_rx = shutdown_rx.clone();
        health_server_handle = Some(tokio::spawn(async move {
            match TcpListener::bind(addr).await {
                Ok(listener) => {
                    let shutdown = async move {
                        if *health_shutdown_rx.borrow() {
                            return;
                        }
                        let _ = health_shutdown_rx.changed().await;
                    };
                    if let Err(e) = axum::serve(listener, app)
                        .with_graceful_shutdown(shutdown)
                        .await
                    {
                        error!(error=%e, "worker health server exited");
                    }
                }
                Err(e) => error!(error=%e, "worker health bind failed"),
            }
        }));
    }

    let relay_repo = repo.clone();
    let relay_nats = nats.clone();
    let relay_metrics = metrics.clone();
    let relay_cfg = OutboxRelayConfig {
        batch_size: config.outbox_relay.batch_size as i64,
        worker_id: config.outbox_relay.worker_id.clone(),
        max_attempts: config.outbox_relay.max_attempts,
    };

    let pool_consumer = pool.clone();
    let nats_consumer = nats.clone();
    let registry_consumer = registry.clone();
    let metrics_consumer = metrics.clone();
    let runtime_cfgs: Vec<ConsumerRuntimeConfig> = consumer_names
        .into_iter()
        .map(|consumer_name| ConsumerRuntimeConfig {
            stream_name: events_stream_name.clone(),
            consumer_name,
            max_messages: config.worker.batch_size as usize,
        })
        .collect();

    let pool_dlq = pool.clone();
    let nats_dlq = nats.clone();
    let env_dlq = env.clone();
    let mut dlq_subscription = if role.includes_dlq() && config.dlq_watcher.enabled {
        Some(
            nats.client
                .subscribe(JS_ADVISORY_SUBJECT)
                .await
                .context("worker subscribe dlq advisory failed")?,
        )
    } else {
        None
    };

    let mut shutdown_rx_loop = shutdown_rx.clone();
    let license_service = registry.license_service.clone();
    let payment_service = PaymentService {
        pool: pool.clone(),
        redis: registry.redis_state.as_deref().cloned(),
        env: env.clone(),
        config: config.payment.clone(),
    };
    let mut maintenance_handles = Vec::new();
    if role.includes_maintenance() && config.worker.enabled && config.worker.maintenance.enabled {
        if config.worker.maintenance.order_timeout.enabled {
            maintenance_handles.push(tokio::spawn(run_order_timeout_scheduler(
                payment_service.clone(),
                config.worker.maintenance.order_timeout.clone(),
                shutdown_rx.clone(),
            )));
        }
        if config.worker.maintenance.payment_reconcile.enabled {
            maintenance_handles.push(tokio::spawn(run_payment_reconcile_scheduler(
                payment_service.clone(),
                config.worker.maintenance.payment_reconcile.clone(),
                shutdown_rx.clone(),
            )));
        }
        if config.gateway.quota_reconcile_interval_ms > 0 {
            maintenance_handles.push(tokio::spawn(run_quota_reconcile_scheduler(
                pool.clone(),
                registry.redis_state.clone(),
                env.clone(),
                config.gateway.quota_reconcile_interval_ms,
                shutdown_rx.clone(),
            )));
        }
        if config.metering.enabled && config.metering.export_interval_ms > 0 {
            let exporter: Arc<dyn MeteringExporter> =
                if config.metering.provider.eq_ignore_ascii_case("openmeter")
                    && config.metering.openmeter.exporter_enabled
                {
                    Arc::new(OpenMeterExporter::new(
                        config.metering.openmeter.endpoint.clone(),
                        config.metering.openmeter.source.clone(),
                        config.metering.openmeter.api_token.clone(),
                        config.metering.openmeter.timeout_ms,
                    ))
                } else {
                    Arc::new(NoopMeteringExporter)
                };
            maintenance_handles.push(tokio::spawn(run_metering_export_scheduler(
                pool.clone(),
                exporter,
                config.metering.export_batch_size,
                config.metering.export_interval_ms,
                shutdown_rx.clone(),
            )));
        }
        if config.chain_anchor.enabled && config.chain_anchor.register_in_worker_main {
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
    }
    loop {
        if *shutdown_rx_loop.borrow() {
            info!("worker loop stopping due to shutdown request");
            break;
        }

        if role.includes_relay()
            && config.outbox_relay.enabled
            && let Err(e) =
                run_relay_loop_once(&relay_repo, &relay_nats, &relay_metrics, &relay_cfg).await
        {
            error!(error=%e, "relay loop failed");
        }

        if role.includes_consumer() && config.worker.enabled {
            let concurrency = config.worker.concurrency.max(1) as usize;
            let mut tasks = Vec::with_capacity(concurrency * runtime_cfgs.len());
            for runtime_cfg in &runtime_cfgs {
                for _ in 0..concurrency {
                    tasks.push(run_consumer_loop_once(
                        &pool_consumer,
                        &nats_consumer,
                        &registry_consumer,
                        &metrics_consumer,
                        runtime_cfg,
                    ));
                }
            }
            for res in join_all(tasks).await {
                if let Err(e) = res {
                    error!(error=%e, "consumer loop failed");
                }
            }
        }

        if role.includes_consumer()
            && config.worker.enabled
            && let Some(dispatcher) = registry.email_dispatcher.clone()
            && let Err(e) = dispatcher.process_due_once(20).await
        {
            error!(error=?e, "email outbox poller failed");
        }

        if role.includes_consumer()
            && config.worker.enabled
            && config.license.enabled
            && let Some(license_service) = &license_service
            && let Err(e) = license_service.process_expired_licenses_once(100).await
        {
            error!(error=?e, "license expiry worker iteration failed");
        }

        if role.includes_dlq() && config.dlq_watcher.enabled {
            if let Some(ref mut sub) = dlq_subscription {
                if let Err(e) = run_dlq_watcher_once(&pool_dlq, &nats_dlq, &env_dlq, sub, 100).await
                {
                    error!(error=%e, "dlq watcher loop failed");
                }
            } else {
                error!("dlq watcher is enabled but advisory subscription is missing");
            }
        }

        tokio::select! {
            _ = time::sleep(Duration::from_millis(config.outbox_relay.poll_interval_ms)) => {}
            changed = shutdown_rx_loop.changed() => {
                if changed.is_err() {
                    warn!("worker shutdown channel closed; stopping loop");
                    break;
                }
                if *shutdown_rx_loop.borrow() {
                    info!("worker loop stopping due to shutdown signal");
                    break;
                }
            }
        }
    }

    if let Err(e) = nats.drain().await {
        error!(error=%e, "worker nats drain failed during shutdown");
    } else {
        info!("worker nats drained");
    }

    for handle in maintenance_handles {
        if let Err(e) = handle.await {
            error!(error=?e, "maintenance scheduler join failed");
        }
    }

    if let Some(handle) = health_server_handle
        && let Err(e) = handle.await
    {
        error!(error=?e, "worker health server join failed");
    }

    signal_task.abort();
    Ok(())
}

async fn shutdown_signal() -> &'static str {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};

        let mut term = match signal(SignalKind::terminate()) {
            Ok(sig) => Some(sig),
            Err(e) => {
                warn!(error=%e, "worker failed to install SIGTERM handler; fallback to ctrl_c only");
                None
            }
        };

        if let Some(ref mut sigterm) = term {
            tokio::select! {
                _ = tokio::signal::ctrl_c() => "ctrl_c",
                _ = sigterm.recv() => "sigterm",
            }
        } else {
            let _ = tokio::signal::ctrl_c().await;
            "ctrl_c"
        }
    }

    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
        "ctrl_c"
    }
}

async fn run_order_timeout_scheduler(
    payment_service: PaymentService,
    cfg: WorkerMaintenanceTaskConfig,
    mut shutdown_rx: watch::Receiver<bool>,
) {
    let mut ticker = time::interval(Duration::from_millis(cfg.interval_ms.max(1)));
    ticker.set_missed_tick_behavior(time::MissedTickBehavior::Skip);

    loop {
        tokio::select! {
            _ = ticker.tick() => {
                let fut = payment_service.process_order_timeout_once(cfg.batch_size.max(1) as i64);
                match time::timeout(Duration::from_millis(cfg.iteration_timeout_ms.max(1)), fut).await {
                    Ok(Ok(processed)) => {
                        if processed > 0 {
                            info!(processed, "order-timeout scheduler processed expired orders");
                        }
                    }
                    Ok(Err(e)) => {
                        error!(error=?e, "order-timeout scheduler iteration failed");
                    }
                    Err(_) => {
                        error!("order-timeout scheduler iteration timed out");
                    }
                }
            }
            changed = shutdown_rx.changed() => {
                if changed.is_err() || *shutdown_rx.borrow() {
                    info!("order-timeout scheduler stopping");
                    break;
                }
            }
        }
    }
}

async fn run_payment_reconcile_scheduler(
    payment_service: PaymentService,
    cfg: WorkerMaintenanceTaskConfig,
    mut shutdown_rx: watch::Receiver<bool>,
) {
    let mut ticker = time::interval(Duration::from_millis(cfg.interval_ms.max(1)));
    ticker.set_missed_tick_behavior(time::MissedTickBehavior::Skip);

    loop {
        tokio::select! {
            _ = ticker.tick() => {
                let fut = payment_service.process_payment_reconcile_once(cfg.batch_size.max(1) as i64);
                match time::timeout(Duration::from_millis(cfg.iteration_timeout_ms.max(1)), fut).await {
                    Ok(Ok(processed)) => {
                        if processed > 0 {
                            info!(processed, "payment-reconcile scheduler processed payments");
                        }
                    }
                    Ok(Err(e)) => {
                        error!(error=?e, "payment-reconcile scheduler iteration failed");
                    }
                    Err(_) => {
                        error!("payment-reconcile scheduler iteration timed out");
                    }
                }
            }
            changed = shutdown_rx.changed() => {
                if changed.is_err() || *shutdown_rx.borrow() {
                    info!("payment-reconcile scheduler stopping");
                    break;
                }
            }
        }
    }
}

async fn run_metering_export_scheduler(
    pool: sqlx::PgPool,
    exporter: Arc<dyn MeteringExporter>,
    batch_size: u64,
    interval_ms: u64,
    mut shutdown_rx: watch::Receiver<bool>,
) {
    let mut ticker = time::interval(Duration::from_millis(interval_ms.max(1)));
    ticker.set_missed_tick_behavior(time::MissedTickBehavior::Skip);

    loop {
        tokio::select! {
            _ = ticker.tick() => {
                match process_metering_export_jobs_once(&pool, exporter.as_ref(), batch_size as i64).await {
                    Ok(processed) if processed > 0 => info!(processed, provider=%exporter.provider(), "metering export scheduler processed jobs"),
                    Ok(_) => {}
                    Err(e) => error!(error=?e, provider=%exporter.provider(), "metering export iteration failed"),
                }
            }
            changed = shutdown_rx.changed() => {
                if changed.is_err() || *shutdown_rx.borrow() {
                    info!("metering export scheduler stopping");
                    break;
                }
            }
        }
    }
}

async fn process_metering_export_jobs_once(
    pool: &sqlx::PgPool,
    exporter: &dyn MeteringExporter,
    batch_size: i64,
) -> anyhow::Result<usize> {
    let provider = exporter.provider();
    let rows = sqlx::query(
        r#"
        SELECT
          j.id AS job_id,
          j.usage_event_id,
          j.attempts,
          u.event_id,
          u.event_type,
          u.subject_type,
          u.subject_id,
          u.buyer_id,
          u.usage_unit,
          u.usage_value,
          u.occurred_at,
          u.payload
        FROM metering_export_jobs j
        JOIN usage_events u ON u.id = j.usage_event_id
        WHERE j.provider = $1
          AND j.status IN ('pending','failed')
          AND (j.next_retry_at IS NULL OR j.next_retry_at <= NOW())
        ORDER BY j.created_at ASC
        LIMIT $2
        "#,
    )
    .bind(provider)
    .bind(batch_size)
    .fetch_all(pool)
    .await?;

    let mut processed = 0usize;
    for row in rows {
        let job_id: Uuid = row.try_get("job_id")?;
        let usage_event_id: Uuid = row.try_get("usage_event_id")?;
        let attempts_before: i32 = row.try_get("attempts")?;

        let updated = sqlx::query(
            "UPDATE metering_export_jobs SET status='running', attempts=attempts+1, updated_at=NOW() WHERE id=$1 AND status IN ('pending','failed') RETURNING attempts",
        )
        .bind(job_id)
        .fetch_optional(pool)
        .await?;
        if updated.is_none() {
            continue;
        }

        let event = MeteringEvent {
            usage_event_id,
            event_id: row.try_get("event_id")?,
            event_type: row.try_get("event_type")?,
            subject_type: row.try_get("subject_type")?,
            subject_id: row.try_get("subject_id")?,
            buyer_id: row.try_get("buyer_id")?,
            usage_unit: row.try_get("usage_unit")?,
            usage_value: row.try_get("usage_value")?,
            occurred_at: row.try_get("occurred_at")?,
            payload: row.try_get("payload")?,
        };

        match exporter.export(&event).await {
            Ok(provider_event_id) => {
                sqlx::query(
                    "UPDATE metering_export_jobs SET status='completed', provider_event_id=$2, failure_message=NULL, next_retry_at=NULL, updated_at=NOW() WHERE id=$1",
                )
                .bind(job_id)
                .bind(provider_event_id.as_deref())
                .execute(pool)
                .await?;
                sqlx::query(
                    "UPDATE usage_events SET exported_to_metering=true, exported_at=NOW() WHERE id=$1",
                )
                .bind(usage_event_id)
                .execute(pool)
                .await?;
                processed += 1;
            }
            Err(err) => {
                let retry_in_secs = (i64::from(attempts_before.max(0)) + 1).min(30) * 15;
                sqlx::query(
                    "UPDATE metering_export_jobs SET status='failed', failure_message=$2, next_retry_at=NOW() + ($3::text || ' seconds')::interval, updated_at=NOW() WHERE id=$1",
                )
                .bind(job_id)
                .bind(err.to_string())
                .bind(retry_in_secs.to_string())
                .execute(pool)
                .await?;
            }
        }
    }

    Ok(processed)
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
                if let Err(e) = insert_system_outbox_event(&pool, &env, "chain.receipt.poll.tick.v1", "chain_scheduler", None, json!({})).await {
                    error!(error=?e, "chain receipt poll tick scheduler iteration failed");
                }
            }
            changed = shutdown_rx.changed() => {
                if changed.is_err() || *shutdown_rx.borrow() {
                    info!("chain receipt poll tick scheduler stopping");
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
                    json!({}),
                ).await {
                    error!(error=?e, "chain automation tick scheduler iteration failed");
                }
            }
            changed = shutdown_rx.changed() => {
                if changed.is_err() || *shutdown_rx.borrow() {
                    info!("chain automation tick scheduler stopping");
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

#[derive(Clone)]
struct HandlerRegistryState {
    registry: HandlerRegistry,
    email_dispatcher: Option<EmailOutboxDispatcher>,
    redis_state: Option<Arc<infra_redis::RedisState>>,
    license_service: Option<Arc<LicenseService>>,
}

impl std::ops::Deref for HandlerRegistryState {
    type Target = HandlerRegistry;

    fn deref(&self) -> &Self::Target {
        &self.registry
    }
}

impl std::ops::DerefMut for HandlerRegistryState {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.registry
    }
}

#[allow(clippy::too_many_arguments)]
fn build_handler_registry_state(
    pool: sqlx::PgPool,
    env: String,
    license_config: infra_config::LicenseConfig,
    gateway_config: infra_config::GatewayConfig,
    chain_anchor_config: infra_config::ChainAnchorConfig,
    chain_contracts_config: infra_config::ChainContractsConfig,
    storage: Arc<dyn ObjectStorage>,
    iceberg: Arc<dyn IcebergRegistrar>,
    query_engine: Arc<ClickHouseQueryEngine>,
    pii_runtime: PiiRuntime,
    staging_bucket: String,
    mailer: Arc<dyn Mailer>,
    redis_state: Option<Arc<infra_redis::RedisState>>,
) -> anyhow::Result<HandlerRegistryState> {
    let mut registry = HandlerRegistry::default();
    let license_service = Arc::new(LicenseService::new(
        pool.clone(),
        redis_state.as_deref().cloned(),
        env.clone(),
        license_config,
    ));
    registry
        .register(Arc::new(LicenseIssuerHandler::new(license_service.clone())))
        .map_err(anyhow::Error::msg)?;
    let email_dispatcher = EmailOutboxDispatcher::new(pool.clone(), mailer, redis_state.clone());
    registry
        .register(Arc::new(EmailSendRequestedHandler::new(
            email_dispatcher.clone(),
        )))
        .map_err(anyhow::Error::msg)?;
    registry
        .register(Arc::new(ReviewNotificationHandler::new(
            pool.clone(),
            env.clone(),
            redis_state.clone(),
        )))
        .map_err(anyhow::Error::msg)?;
    registry
        .register(Arc::new(AuditAppendHandler::new(pool.clone())))
        .map_err(anyhow::Error::msg)?;
    registry
        .register(Arc::new(QualityProfileRequestedHandler::default()))
        .map_err(anyhow::Error::msg)?;
    registry
        .register(Arc::new(FileScanRequestedHandler::default()))
        .map_err(anyhow::Error::msg)?;
    if chain_anchor_config.enabled && chain_anchor_config.register_in_worker_main {
        let chain_services = ChainHandlerServices::new(
            pool.clone(),
            redis_state.clone(),
            env.clone(),
            chain_anchor_config,
            chain_contracts_config,
        )
        .map_err(anyhow::Error::msg)?;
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
    }
    registry
        .register(Arc::new(AccessEventsHandler::new(
            pool.clone(),
            redis_state.clone(),
            env.clone(),
            &gateway_config,
        )))
        .map_err(anyhow::Error::msg)?;
    registry
        .register(Arc::new(DataAssetFileUploadedHandler::new(
            pool,
            env,
            storage,
            iceberg,
            query_engine,
            pii_runtime,
            staging_bucket,
        )))
        .map_err(anyhow::Error::msg)?;
    Ok(HandlerRegistryState {
        registry,
        email_dispatcher: Some(email_dispatcher),
        redis_state,
        license_service: Some(license_service),
    })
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

fn default_consumers(env: &str, stream: &str) -> Vec<ConsumerSpec> {
    vec![
        ConsumerSpec {
            stream: stream.to_string(),
            durable_name: "email-worker".to_string(),
            filter_subject: format!("hermes.{env}.email.>"),
            max_deliver: 5,
            ack_wait: Duration::from_secs(60),
        },
        ConsumerSpec {
            stream: stream.to_string(),
            durable_name: "notification-worker".to_string(),
            filter_subject: format!("hermes.{env}.asset.review.>"),
            max_deliver: 5,
            ack_wait: Duration::from_secs(60),
        },
        ConsumerSpec {
            stream: stream.to_string(),
            durable_name: "chain-asset-version-worker".to_string(),
            filter_subject: format!("hermes.{env}.asset.version.>"),
            max_deliver: 8,
            ack_wait: Duration::from_secs(120),
        },
        ConsumerSpec {
            stream: stream.to_string(),
            durable_name: "audit-worker".to_string(),
            filter_subject: format!("hermes.{env}.audit.>"),
            max_deliver: 5,
            ack_wait: Duration::from_secs(30),
        },
        ConsumerSpec {
            stream: stream.to_string(),
            durable_name: "chain-worker".to_string(),
            filter_subject: format!("hermes.{env}.chain.>"),
            max_deliver: 8,
            ack_wait: Duration::from_secs(120),
        },
        ConsumerSpec {
            stream: stream.to_string(),
            durable_name: "quality-worker".to_string(),
            filter_subject: format!("hermes.{env}.quality.>"),
            max_deliver: 5,
            ack_wait: Duration::from_secs(300),
        },
        ConsumerSpec {
            stream: stream.to_string(),
            durable_name: "file-worker".to_string(),
            filter_subject: format!("hermes.{env}.file.>"),
            max_deliver: 5,
            ack_wait: Duration::from_secs(300),
        },
        ConsumerSpec {
            stream: stream.to_string(),
            durable_name: "authz-worker".to_string(),
            filter_subject: format!("hermes.{env}.authz.>"),
            max_deliver: 5,
            ack_wait: Duration::from_secs(30),
        },
        ConsumerSpec {
            stream: stream.to_string(),
            durable_name: "license-worker".to_string(),
            filter_subject: format!("hermes.{env}.order.>"),
            max_deliver: 10,
            ack_wait: Duration::from_secs(120),
        },
        ConsumerSpec {
            stream: stream.to_string(),
            durable_name: "license-events-worker".to_string(),
            filter_subject: format!("hermes.{env}.license.>"),
            max_deliver: 10,
            ack_wait: Duration::from_secs(120),
        },
        ConsumerSpec {
            stream: stream.to_string(),
            durable_name: "access-grant-events-worker".to_string(),
            filter_subject: format!("hermes.{env}.access_grant.>"),
            max_deliver: 10,
            ack_wait: Duration::from_secs(120),
        },
        ConsumerSpec {
            stream: stream.to_string(),
            durable_name: "download-events-worker".to_string(),
            filter_subject: format!("hermes.{env}.download.>"),
            max_deliver: 10,
            ack_wait: Duration::from_secs(120),
        },
        ConsumerSpec {
            stream: stream.to_string(),
            durable_name: "usage-events-worker".to_string(),
            filter_subject: format!("hermes.{env}.usage.>"),
            max_deliver: 10,
            ack_wait: Duration::from_secs(120),
        },
        ConsumerSpec {
            stream: stream.to_string(),
            durable_name: "license-token-events-worker".to_string(),
            filter_subject: format!("hermes.{env}.license_token.>"),
            max_deliver: 10,
            ack_wait: Duration::from_secs(120),
        },
        ConsumerSpec {
            stream: stream.to_string(),
            durable_name: "gateway-events-worker".to_string(),
            filter_subject: format!("hermes.{env}.gateway.>"),
            max_deliver: 10,
            ack_wait: Duration::from_secs(120),
        },
    ]
}

fn select_consumer_names(
    role: WorkerRole,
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
    default_consumers(env, stream)
        .into_iter()
        .map(|c| c.durable_name)
        .collect()
}

async fn healthz() -> Json<serde_json::Value> {
    Json(serde_json::json!({"status":"ok"}))
}

async fn readyz(
    axum::extract::State(state): axum::extract::State<HealthState>,
) -> Json<serde_json::Value> {
    let db_ok = sqlx::query_scalar::<_, i32>("SELECT 1")
        .fetch_one(&state.pool)
        .await
        .is_ok();

    let admin = JetStreamAdmin::new(state.nats.clone());
    let events_stream_ok = admin.stream_exists(&state.events_stream).await;
    let dlq_stream_ok = admin.stream_exists(&state.dlq_stream).await;

    let mut missing_consumers = Vec::new();
    for consumer in state.consumers.iter() {
        if !admin
            .consumer_exists(&state.events_stream, consumer.as_str())
            .await
        {
            missing_consumers.push(consumer.clone());
        }
    }

    let ready = db_ok && events_stream_ok && dlq_stream_ok && missing_consumers.is_empty();
    Json(serde_json::json!({
        "status": if ready { "ok" } else { "error" },
        "checks": {
            "database": if db_ok { "ok" } else { "error" },
            "events_stream": if events_stream_ok { "ok" } else { "error" },
            "dlq_stream": if dlq_stream_ok { "ok" } else { "error" },
            "consumers": if missing_consumers.is_empty() { "ok" } else { "error" }
        },
        "missing_consumers": missing_consumers
    }))
}

async fn metrics_handler(axum::extract::State(state): axum::extract::State<HealthState>) -> String {
    if let Ok(open) = sqlx::query_scalar::<_, i64>(
        "SELECT COUNT(*) FROM dead_letter_events WHERE status = 'open'",
    )
    .fetch_one(&state.pool)
    .await
    {
        WorkerMetrics::set(&state.metrics.dlq_open_total, open.max(0) as u64);
    }

    if let Ok(replayed_total) = sqlx::query_scalar::<_, i64>(
        "SELECT COALESCE(SUM(replay_count), 0) FROM dead_letter_events",
    )
    .fetch_one(&state.pool)
    .await
    {
        WorkerMetrics::set(
            &state.metrics.dlq_replay_total,
            replayed_total.max(0) as u64,
        );
    }

    let admin = JetStreamAdmin::new(state.nats.clone());
    let mut lag_total: u64 = 0;
    for consumer in state.consumers.iter() {
        if let Ok(pending) = admin
            .consumer_pending(&state.events_stream, consumer.as_str())
            .await
        {
            lag_total = lag_total.saturating_add(pending);
        }
    }
    WorkerMetrics::set(&state.metrics.nats_consumer_lag, lag_total);

    state.metrics.render_prometheus()
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use infra_config::AppConfig;

    use super::{
        ChainAnchorJobCreatorHandler, ChainHandlerServices, ChainReceiptPollerHandler,
        ChainTransactionSubmitterHandler, HandlerRegistry, LicenseChainSyncHandler,
        MerkleBatchBuilderHandler, WorkerRole, default_consumers, default_event_subjects,
        select_consumer_names,
    };

    #[test]
    fn worker_role_inclusion_matrix_is_correct() {
        assert!(WorkerRole::Relay.includes_relay());
        assert!(!WorkerRole::Relay.includes_consumer());
        assert!(!WorkerRole::Relay.includes_maintenance());
        assert!(!WorkerRole::Relay.includes_dlq());

        assert!(!WorkerRole::Consumer.includes_relay());
        assert!(WorkerRole::Consumer.includes_consumer());
        assert!(!WorkerRole::Consumer.includes_maintenance());
        assert!(!WorkerRole::Consumer.includes_dlq());

        assert!(!WorkerRole::Maintenance.includes_relay());
        assert!(!WorkerRole::Maintenance.includes_consumer());
        assert!(WorkerRole::Maintenance.includes_maintenance());
        assert!(!WorkerRole::Maintenance.includes_dlq());

        assert!(!WorkerRole::Dlq.includes_relay());
        assert!(!WorkerRole::Dlq.includes_consumer());
        assert!(!WorkerRole::Dlq.includes_maintenance());
        assert!(WorkerRole::Dlq.includes_dlq());

        assert!(WorkerRole::All.includes_relay());
        assert!(WorkerRole::All.includes_consumer());
        assert!(WorkerRole::All.includes_maintenance());
        assert!(WorkerRole::All.includes_dlq());
    }

    #[test]
    fn event_subjects_and_consumers_are_namespace_scoped() {
        let env = "itest";
        let stream = "HERMES_EVENTS";
        let subjects = default_event_subjects(env);
        assert_eq!(subjects.len(), 16);
        assert!(subjects.iter().all(|s| s.starts_with("hermes.itest.")));

        let consumers = default_consumers(env, stream);
        assert_eq!(consumers.len(), 15);
        assert!(
            consumers
                .iter()
                .all(|c| c.stream == stream && c.filter_subject.starts_with("hermes.itest."))
        );
        let names: std::collections::HashSet<&str> =
            consumers.iter().map(|c| c.durable_name.as_str()).collect();
        assert!(names.contains("license-events-worker"));
        assert!(names.contains("access-grant-events-worker"));
        assert!(names.contains("chain-asset-version-worker"));
        assert!(names.contains("download-events-worker"));
        assert!(names.contains("usage-events-worker"));
        assert!(names.contains("license-token-events-worker"));
        assert!(names.contains("gateway-events-worker"));
    }

    #[test]
    fn consumer_role_defaults_to_all_consumers_when_unspecified() {
        let env = "itest";
        let stream = "HERMES_EVENTS";
        let selected = select_consumer_names(WorkerRole::Consumer, None, env, stream);
        assert_eq!(selected.len(), 15);
        assert!(selected.contains(&"license-events-worker".to_string()));
        assert!(selected.contains(&"access-grant-events-worker".to_string()));
        assert!(selected.contains(&"chain-asset-version-worker".to_string()));
        assert!(selected.contains(&"download-events-worker".to_string()));
        assert!(selected.contains(&"usage-events-worker".to_string()));
        assert!(selected.contains(&"license-token-events-worker".to_string()));
        assert!(selected.contains(&"gateway-events-worker".to_string()));
    }

    #[test]
    fn explicit_consumer_selection_still_works() {
        let env = "itest";
        let stream = "HERMES_EVENTS";
        let selected = select_consumer_names(
            WorkerRole::Consumer,
            Some("license-events-worker".to_string()),
            env,
            stream,
        );
        assert_eq!(selected, vec!["license-events-worker".to_string()]);
    }

    #[tokio::test]
    async fn default_registry_contract_subjects_match() {
        let mut registry = HandlerRegistry::default();
        let mut cfg = AppConfig::load().expect("config");
        let pk_env = "TEST_CHAIN_ANCHOR_PRIVATE_KEY";
        let salt_root = "TEST_CHAIN_SALT_ROOT";
        let salt_asset = "TEST_CHAIN_SALT_ASSET";
        let salt_version = "TEST_CHAIN_SALT_VERSION";
        let salt_quality = "TEST_CHAIN_SALT_QUALITY";
        let salt_license = "TEST_CHAIN_SALT_LICENSE";
        let salt_grant = "TEST_CHAIN_SALT_GRANT";
        let salt_delivery = "TEST_CHAIN_SALT_DELIVERY";
        let salt_usage = "TEST_CHAIN_SALT_USAGE";
        let salt_audit = "TEST_CHAIN_SALT_AUDIT";
        unsafe {
            std::env::set_var(
                pk_env,
                "0xac0974bec39a17e36ba4a6b4d238ff944bacb478cbed5efcae784d7bf4f2ff80",
            );
            std::env::set_var(salt_root, "root");
            std::env::set_var(salt_asset, "asset");
            std::env::set_var(salt_version, "version");
            std::env::set_var(salt_quality, "quality");
            std::env::set_var(salt_license, "license");
            std::env::set_var(salt_grant, "grant");
            std::env::set_var(salt_delivery, "delivery");
            std::env::set_var(salt_usage, "usage");
            std::env::set_var(salt_audit, "audit");
        }
        cfg.chain_anchor.wallets.anchor.private_key_env = pk_env.to_string();
        cfg.chain_anchor.salt_manager.root_key_env = salt_root.to_string();
        cfg.chain_anchor.salt_manager.asset_salt_env = salt_asset.to_string();
        cfg.chain_anchor.salt_manager.version_salt_env = salt_version.to_string();
        cfg.chain_anchor.salt_manager.quality_salt_env = salt_quality.to_string();
        cfg.chain_anchor.salt_manager.license_salt_env = salt_license.to_string();
        cfg.chain_anchor.salt_manager.grant_salt_env = salt_grant.to_string();
        cfg.chain_anchor.salt_manager.delivery_salt_env = salt_delivery.to_string();
        cfg.chain_anchor.salt_manager.usage_salt_env = salt_usage.to_string();
        cfg.chain_anchor.salt_manager.audit_salt_env = salt_audit.to_string();
        let pool = sqlx::postgres::PgPoolOptions::new()
            .connect_lazy("postgres://localhost/worker_main_registry_test")
            .expect("lazy pool");
        let chain = ChainHandlerServices::new(
            pool.clone(),
            None,
            "dev".to_string(),
            cfg.chain_anchor.clone(),
            cfg.chain_contracts.clone(),
        )
        .expect("chain services");
        registry
            .register(Arc::new(super::AuditAppendHandler::new(pool)))
            .expect("register audit");
        registry
            .register(Arc::new(ChainAnchorJobCreatorHandler::new(chain.clone())))
            .expect("register chain job creator");
        registry
            .register(Arc::new(ChainTransactionSubmitterHandler::new(
                chain.clone(),
            )))
            .expect("register tx submitter");
        registry
            .register(Arc::new(ChainReceiptPollerHandler::new(chain.clone())))
            .expect("register receipt poller");
        registry
            .register(Arc::new(LicenseChainSyncHandler::new(chain.clone())))
            .expect("register license sync");
        registry
            .register(Arc::new(MerkleBatchBuilderHandler::new(chain.clone())))
            .expect("register merkle builder");

        assert_eq!(
            registry
                .find_by_subject("hermes.dev.audit.log.created.v1")
                .len(),
            2
        );
        assert_eq!(
            registry
                .find_by_subject("hermes.dev.license.issued.v1")
                .len(),
            1
        );
        assert_eq!(
            registry
                .find_by_subject("hermes.dev.chain.anchor.job_created.v1")
                .len(),
            1
        );
        assert_eq!(
            registry
                .find_by_subject("hermes.dev.chain.tx.submitted.v1")
                .len(),
            1
        );
        assert_eq!(
            registry
                .find_by_subject("hermes.dev.license.chain_sync_requested.v1")
                .len(),
            1
        );
        assert_eq!(
            registry
                .find_by_subject("hermes.dev.license.chain_submitted.v1")
                .len(),
            1
        );
        assert_eq!(
            registry
                .find_by_subject("hermes.dev.license.chain_synced.v1")
                .len(),
            1
        );
        assert_eq!(
            registry
                .find_by_subject("hermes.dev.license.chain_failed.v1")
                .len(),
            1
        );
        assert_eq!(
            registry
                .find_by_subject("hermes.dev.license.chain_reorged.v1")
                .len(),
            1
        );
        assert_eq!(
            registry
                .find_by_subject("hermes.dev.usage.recorded.v1")
                .len(),
            1
        );
    }
}
