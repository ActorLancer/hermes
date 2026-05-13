use anyhow::Context;
use infra_config::AppConfig;
use infra_observability::{init::init_observability, panic::install_panic_hook};
use tracing::info;
use worker_main::WorkerRole;

use crate::cli::ServeArgs;

pub async fn run(args: ServeArgs) -> anyhow::Result<()> {
    let mut config = AppConfig::load().context("failed to load app config")?;

    if let Some(host) = args.host {
        config.http.host = host;
    }
    if let Some(port) = args.port {
        config.http.port = port;
    }

    let _observability_guard =
        init_observability(config.logging.clone()).context("failed to initialize observability")?;

    // 安装 panic hook，捕获未处理的 panic 并打印堆栈跟踪
    install_panic_hook();

    info!(
        app_name = %config.logging.app_name,
        app_version = %config.logging.app_version,
        environment = ?config.logging.environment,
        "application starting"
    );

    info!(address = %config.bind_addr(), "http server listening");

    if args.with_workers || config.worker.auto_start_in_serve {
        let worker_cfg = config.clone();
        tokio::spawn(async move {
            if let Err(err) = worker_main::run_embedded(worker_cfg, WorkerRole::All, None).await {
                tracing::error!(error = %err, "embedded worker runtime exited unexpectedly");
            }
        });
    }

    api_server::app::run(config).await
}
