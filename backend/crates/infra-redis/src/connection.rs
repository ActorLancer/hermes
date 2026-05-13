use std::time::Duration;

use deadpool_redis::{Config as DeadpoolConfig, Pool, Runtime};
use infra_config::RedisConfig;
use secrecy::ExposeSecret;
use tracing::info;

use crate::{error::InfraRedisError, key::prefixed};

#[derive(Debug, Clone)]
pub struct RedisState {
    pub pool: Pool,
    pub key_prefix: String,
    pub cleanup_patterns: Vec<String>,
}

impl RedisState {
    pub fn prefixed_key(&self, key: &str) -> String {
        prefixed(&self.key_prefix, key)
    }
}

pub async fn connect_redis(config: &RedisConfig) -> Result<Option<RedisState>, InfraRedisError> {
    if !config.enabled {
        return Ok(None);
    }

    let mut pool_cfg = DeadpoolConfig::from_url(config.url.expose_secret());
    pool_cfg.pool = Some(deadpool_redis::PoolConfig {
        max_size: config.max_connections,
        timeouts: deadpool_redis::Timeouts {
            wait: Some(Duration::from_secs(config.pool_timeout_secs)),
            create: Some(Duration::from_secs(config.connect_timeout_secs)),
            recycle: Some(Duration::from_secs(config.command_timeout_secs)),
        },
        ..Default::default()
    });

    let pool = pool_cfg
        .create_pool(Some(Runtime::Tokio1))
        .map_err(|err| InfraRedisError::Connect(err.to_string()))?;

    let mut conn = pool.get().await?;
    let pong: String = redis::cmd("PING")
        .query_async(&mut conn)
        .await
        .map_err(|err| InfraRedisError::Connect(err.to_string()))?;

    if pong != "PONG" {
        return Err(InfraRedisError::Connect(format!(
            "unexpected ping response: {pong}"
        )));
    }

    info!(
        max_connections = config.max_connections,
        key_prefix = %config.key_prefix,
        "redis pool initialized"
    );

    Ok(Some(RedisState {
        pool,
        key_prefix: config.key_prefix.clone(),
        cleanup_patterns: config.cleanup_patterns.clone(),
    }))
}

#[cfg(test)]
mod tests {
    use infra_config::AppConfig;

    use super::connect_redis;

    #[tokio::test]
    async fn connects_to_redis_when_enabled() {
        let config = AppConfig::load().expect("app config should load");
        let redis = connect_redis(&config.redis)
            .await
            .expect("redis connection should succeed")
            .expect("redis should be enabled");

        let mut conn = redis.pool.get().await.expect("pool get should succeed");
        let pong: String = redis::cmd("PING")
            .query_async(&mut conn)
            .await
            .expect("ping should work");
        assert_eq!(pong, "PONG");
    }
}
