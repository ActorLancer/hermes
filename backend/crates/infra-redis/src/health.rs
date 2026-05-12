use serde::Serialize;

use crate::connection::RedisState;

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CheckState {
    Ok,
    Degraded,
    Error,
    Skipped,
}

#[derive(Debug, Clone, Serialize)]
pub struct HealthCheckResult {
    pub status: CheckState,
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

    pub fn degraded(detail: impl Into<String>) -> Self {
        Self {
            status: CheckState::Degraded,
            detail: Some(detail.into()),
        }
    }

    pub fn error(detail: impl Into<String>) -> Self {
        Self {
            status: CheckState::Error,
            detail: Some(detail.into()),
        }
    }

    pub fn skipped(detail: impl Into<String>) -> Self {
        Self {
            status: CheckState::Skipped,
            detail: Some(detail.into()),
        }
    }
}

pub async fn check_redis_health(redis: Option<&RedisState>, required: bool) -> HealthCheckResult {
    let Some(redis) = redis else {
        return HealthCheckResult::skipped("redis disabled");
    };

    match redis.ping().await {
        Ok(_) => HealthCheckResult::ok(),
        Err(err) if required => HealthCheckResult::error(format!("redis ping failed: {err}")),
        Err(err) => HealthCheckResult::degraded(format!("redis ping failed: {err}")),
    }
}

#[cfg(test)]
mod tests {
    use infra_config::AppConfig;

    use crate::{check_redis_health, connect_redis};

    #[tokio::test]
    async fn redis_health_reports_ok_when_available() {
        let cfg = AppConfig::load().expect("app config should load");
        let redis = connect_redis(&cfg.redis)
            .await
            .expect("redis connect should succeed");

        let result = check_redis_health(redis.as_ref(), true).await;
        assert!(matches!(result.status, super::CheckState::Ok));
    }
}
