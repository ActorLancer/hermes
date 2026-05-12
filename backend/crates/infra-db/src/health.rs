//! 数据库健康检查模块
//!
//! 提供数据库连接状态的健康检查功能，用于监控数据库连接状态

use serde::Serialize;

use crate::connection::DbState;

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CheckState {
    Ok,       // 完全健康
    Degraded, // 功能降级但可用
    Error,    // 不可用
    Skipped,  // 跳过检查
}

#[derive(Debug, Clone, Serialize)]
pub struct HealthCheckResult {
    pub status: CheckState,

    // JSON序列化时，`None` 值不输出该字段
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

impl HealthCheckResult {
    pub fn ok() -> Self {
        Self {
            status: CheckState::Ok,
            detail: None,
        }
    }

    pub fn error(detail: impl Into<String>) -> Self {
        Self {
            status: CheckState::Error,
            detail: Some(detail.into()),
        }
    }
}

pub async fn check_database_health(db_state: &DbState) -> HealthCheckResult {
    if let Err(err) = db_state.orm.ping().await {
        return HealthCheckResult::error(format!("seaorm ping failed: {err}"));
    }

    if let Some(pool) = &db_state.sqlx {
        if let Err(err) = sqlx::query_scalar::<_, i32>("SELECT 1")
            .fetch_one(pool)
            .await
        {
            return HealthCheckResult::error(format!("sqlx select failed: {err}"));
        }
    }

    HealthCheckResult::ok()
}

#[cfg(test)]
mod tests {
    use infra_config::AppConfig;

    use crate::{check_database_health, connect_database};

    #[tokio::test]
    async fn reports_database_ok_when_connected() {
        let config = AppConfig::load().expect("app config should load");
        let db_state = connect_database(&config.database)
            .await
            .expect("database should connect");

        let result = check_database_health(&db_state).await;
        assert!(matches!(result.status, super::CheckState::Ok));
    }
}
