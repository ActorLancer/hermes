//! 数据库迁移模块
//!
//! 负责在应用启动时自动执行数据库变更（创建表、添加列等）

use sea_orm::DatabaseConnection;
use sea_orm_migration::prelude::*;
use tracing::info;

use crate::error::InfraDbError;

pub async fn run_migrations(db: &DatabaseConnection) -> Result<(), InfraDbError> {
    info!("running database migrations");
    migration::Migrator::up(db, None) // 无版本限制
        .await
        .map_err(|err| InfraDbError::Migration(err.to_string()))?;
    info!("database migrations completed");
    Ok(())
}

#[cfg(test)]
mod tests {
    use infra_config::AppConfig;

    use crate::{connect_database, run_migrations};

    #[tokio::test]
    async fn migrations_execute_successfully() {
        let config = AppConfig::load().expect("app config should load");
        let db_state = connect_database(&config.database)
            .await
            .expect("database should connect");

        run_migrations(&db_state.orm)
            .await
            .expect("migrations should succeed");
    }
}
