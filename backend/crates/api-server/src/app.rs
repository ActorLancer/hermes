use std::net::SocketAddr;

use anyhow::Context;
use axum::serve;
use domain_kernel::config::AppConfig;
use tokio::net::TcpListener;
use tokio::signal;
use tracing::info;

use crate::{router::build_router, state::AppState};

pub async fn run(config: AppConfig) -> anyhow::Result<()> {
    let state = AppState::new(config.clone());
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

    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => {},
        _ = terminate => {},
    }

    info!("shutdown signal received");
}
