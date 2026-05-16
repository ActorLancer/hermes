use std::time::Duration;

use app_auth::{AccessTokenBlacklist, AppAuthError, AppAuthResult};
use async_trait::async_trait;
use infra_redis::RedisState;
use uuid::Uuid;

#[derive(Clone)]
pub struct RedisAccessTokenBlacklist {
    redis: RedisState,
}

// is_blacklisted 接口的默认实现，不做任何操作
#[derive(Clone, Default)]
pub struct NoopAccessTokenBlacklist;

impl RedisAccessTokenBlacklist {
    pub fn new(redis: RedisState) -> Self {
        Self { redis }
    }

    fn key(jti: Uuid) -> String {
        format!("auth:blacklist:access:{jti}")
    }
}

#[async_trait]
impl AccessTokenBlacklist for RedisAccessTokenBlacklist {
    async fn add_to_blacklist(&self, jti: Uuid, ttl_seconds: u64) -> AppAuthResult<()> {
        self.redis
            .set_string_ex(
                &Self::key(jti),
                "1",
                Duration::from_secs(ttl_seconds.max(1)),
            )
            .await
            .map_err(|err| AppAuthError::ServiceUnavailable(err.to_string()))
    }

    async fn is_blacklisted(&self, jti: Uuid) -> AppAuthResult<bool> {
        self.redis
            .exists(&Self::key(jti))
            .await
            .map_err(|err| AppAuthError::ServiceUnavailable(err.to_string()))
    }
}

#[async_trait]
impl AccessTokenBlacklist for NoopAccessTokenBlacklist {
    async fn add_to_blacklist(&self, _jti: Uuid, _ttl_seconds: u64) -> AppAuthResult<()> {
        // 占位实现，后续可拓展功能
        Ok(())
    }

    async fn is_blacklisted(&self, _jti: Uuid) -> AppAuthResult<bool> {
        // 占位实现，后续可拓展功能
        Ok(false)
    }
}
