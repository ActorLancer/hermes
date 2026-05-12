use std::net::SocketAddr;

use anyhow::Context;
use axum::serve;
use infra_config::AppConfig;
use infra_db::{check_database_health, connect_database, run_migrations};
use infra_redis::connect_redis;
use tokio::net::TcpListener;
use tokio::signal;
use tracing::{info, warn};

use crate::{router::build_router, state::AppState};

pub async fn run(config: AppConfig) -> anyhow::Result<()> {
    let db = connect_database(&config.database)
        .await
        .context("failed to connect database")?;

    if config.database.auto_migrate {
        run_migrations(&db.orm)
            .await
            .context("failed to run database migrations")?;
    }

    let redis = match connect_redis(&config.redis).await {
        Ok(redis) => redis,
        Err(err) if config.redis.required => {
            return Err(err).context("failed to connect required redis");
        }
        Err(err) => {
            warn!(error = %err, "optional redis connection failed, continue without redis");
            None
        }
    };

    let db_health = check_database_health(&db).await;
    info!(status = ?db_health.status, "database warmup health check completed");

    let state = AppState::new(config.clone(), db, redis);
    let app = build_router(state);
    let addr: SocketAddr = config
        .bind_addr()
        .parse()
        .context("failed to parse bind address")?;

    let listener = TcpListener::bind(addr)
        .await
        .context("failed to bind tcp listener")?;
    info!(address = %addr, "api-server listening");

    serve(listener, app)
        .with_graceful_shutdown(shutdown_signal())
        .await
        .context("axum server exited unexpectedly")?;

    Ok(())
}

async fn shutdown_signal() {
    let ctrl_c = async {
        signal::ctrl_c()
            .await
            .expect("failed to install Ctrl+C handler");
    };

    #[cfg(unix)]
    let terminate = async {
        signal::unix::signal(signal::unix::SignalKind::terminate())
            .expect("failed to install SIGTERM handler")
            .recv()
            .await;
    };

    // TODO: 多平台优化
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => {},
        _ = terminate => {},
    }

    info!("shutdown signal received");
}
