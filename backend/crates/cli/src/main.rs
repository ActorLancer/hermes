use anyhow::Context;
use domain_kernel::config::{AppConfig, LogFormat};
use tracing::info;
use tracing_subscriber::fmt;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let config = AppConfig::load().context("failed to load app config")?;

    match config.logging.log_format {
        LogFormat::Pretty => {
            fmt()
                .with_max_level(config.logging.log_level)
                .compact()
                .init();
        }
        LogFormat::Json => {
            fmt().with_max_level(config.logging.log_level).json().init();
        }
    }

    info!(
        app_name = %config.app.app_name,
        app_env = ?config.app.app_env,
        "starting backend via cli entrypoint"
    );

    api_server::app::run(config).await
}
