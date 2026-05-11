use anyhow::Context;
use domain_kernel::config::AppConfig;
use infrastructure_observability::{init::init_observability, panic::install_panic_hook};
use tracing::info;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let config = AppConfig::load().context("failed to load app config")?;

    let _observability_guard =
        init_observability(config.logging.clone()).context("failed to initialize observability")?;

    install_panic_hook();

    info!(
        app_name = %config.logging.app_name,
        app_version = %config.logging.app_version,
        environment = ?config.logging.environment,
        "application starting"
    );

    info!(address = %config.bind_addr(), "http server listening");

    api_server::app::run(config).await
}
