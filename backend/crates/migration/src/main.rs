use sea_orm_migration::prelude::*;
use secrecy::ExposeSecret;

#[tokio::main]
async fn main() {
    if std::env::var_os("DATABASE_URL").is_none() {
        if let Ok(cfg) = infra_config::AppConfig::load() {
            // SAFETY: this binary sets DATABASE_URL once during startup,
            // before spawning threads or starting async work.
            unsafe {
                std::env::set_var("DATABASE_URL", cfg.database.url.expose_secret());
            }
        }
    }

    cli::run_cli(migration::Migrator).await;
}
