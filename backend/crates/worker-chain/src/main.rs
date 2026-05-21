use anyhow::Context;
use infra_config::AppConfig;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let config = AppConfig::load().context("load config")?;
    worker_chain::run(config).await
}
