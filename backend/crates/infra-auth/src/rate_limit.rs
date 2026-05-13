use std::time::Duration;

use app_auth::{AppAuthError, AppAuthResult, RateLimiter};
use async_trait::async_trait;
use infra_redis::RedisState;

#[derive(Clone)]
pub struct RedisRateLimiter {
    redis: RedisState,
}

impl RedisRateLimiter {
    pub fn new(redis: RedisState) -> Self {
        Self { redis }
    }
}

#[async_trait]
impl RateLimiter for RedisRateLimiter {
    async fn check_and_increment(
        &self,
        key: &str,
        max_attempts: u64,
        ttl_seconds: u64,
    ) -> AppAuthResult<()> {
        let current = self
            .redis
            .incr_with_ttl(key, Duration::from_secs(ttl_seconds))
            .await
            .map_err(|err| AppAuthError::ServiceUnavailable(err.to_string()))?;

        if current as u64 > max_attempts {
            return Err(AppAuthError::TooManyAttempts);
        }

        Ok(())
    }

    async fn reset(&self, key: &str) -> AppAuthResult<()> {
        self.redis
            .del(key)
            .await
            .map_err(|err| AppAuthError::ServiceUnavailable(err.to_string()))?;
        Ok(())
    }
}
