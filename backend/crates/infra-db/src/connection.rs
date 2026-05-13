// 数据库连接管理模块
//
// 负责初始化和配置两个数据库访问层

use std::time::Duration;

use infra_config::DatabaseConfig;
use sea_orm::{ConnectOptions, Database, DatabaseConnection};
use secrecy::ExposeSecret;
use sqlx::{PgPool, postgres::PgPoolOptions};
use tracing::{info, warn};

use crate::error::InfraDbError;

// 数据库状态容器
#[derive(Debug, Clone)]
pub struct DbState {
    pub orm: DatabaseConnection,
    pub sqlx: Option<PgPool>,
}

// 配置 SeaORM 和 SQLx 连接池参数并连接
pub async fn connect_database(config: &DatabaseConfig) -> Result<DbState, InfraDbError> {
    connect_database_with_schema(config, None).await
}

pub async fn connect_database_with_schema(
    config: &DatabaseConfig,
    schema: Option<&str>,
) -> Result<DbState, InfraDbError> {
    let database_url = config.url.expose_secret();

    let mut options = ConnectOptions::new(database_url.to_owned());
    if let Some(schema) = schema.filter(|v| !v.trim().is_empty()) {
        options.set_schema_search_path(schema.to_string());
    }
    options
        .max_connections(config.max_connections)
        .min_connections(config.min_connections)
        .connect_timeout(Duration::from_secs(config.connect_timeout_secs))
        .acquire_timeout(Duration::from_secs(config.acquire_timeout_secs))
        .idle_timeout(Duration::from_secs(config.idle_timeout_secs)) // 设置连接关闭前的空闲持续时间
        .max_lifetime(Duration::from_secs(config.max_lifetime_secs))
        .sqlx_logging(config.sql_logging); // 打印 SQL 语句

    info!(
        max_connections = config.max_connections,
        min_connections = config.min_connections,
        sql_logging = config.sql_logging,
        "connecting SeaORM database pool"
    );

    let orm = Database::connect(options)
        .await
        .map_err(|err| InfraDbError::Connection(err.to_string()))?;

    orm.ping()
        .await
        .map_err(|err| InfraDbError::Connection(err.to_string()))?;

    let sqlx = if config.enable_sqlx_pool {
        let pool = PgPoolOptions::new()
            .max_connections(config.sqlx_max_connections)
            .min_connections(0)
            .acquire_timeout(Duration::from_secs(config.acquire_timeout_secs))
            .idle_timeout(Duration::from_secs(config.idle_timeout_secs))
            .max_lifetime(Duration::from_secs(config.max_lifetime_secs))
            .connect(database_url)
            .await
            .map_err(|err| InfraDbError::Connection(err.to_string()))?;

        sqlx::query_scalar::<_, i32>("SELECT 1")
            .fetch_one(&pool)
            .await
            .map_err(|err| InfraDbError::Query(err.to_string()))?;

        info!(
            max_connections = config.sqlx_max_connections,
            "optional SQLx pool initialized"
        );

        Some(pool)
    } else {
        warn!("optional SQLx pool is disabled by configuration");
        None
    };

    Ok(DbState { orm, sqlx })
}

#[cfg(test)]
mod tests {
    use infra_config::AppConfig;

    use super::connect_database;

    #[tokio::test]
    async fn connects_to_database() {
        let config = AppConfig::load().expect("app config should load");
        let db_state = connect_database(&config.database)
            .await
            .expect("database should connect");
        db_state.orm.ping().await.expect("db ping should succeed");
    }
}
