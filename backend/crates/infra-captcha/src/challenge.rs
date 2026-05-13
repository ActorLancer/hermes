use std::time::Duration;

use app_auth::{AppAuthError, AppAuthResult, LoginChallenge, LoginChallengeStore};
use async_trait::async_trait;
use infra_redis::RedisState;
use uuid::Uuid;

#[derive(Clone)]
pub struct RedisLoginChallengeStore {
    redis: RedisState,
}

impl RedisLoginChallengeStore {
    pub fn new(redis: RedisState) -> Self {
        Self { redis }
    }

    fn key(challenge_id: Uuid) -> String {
        format!("auth:login_challenge:{challenge_id}")
    }
}

#[async_trait]
impl LoginChallengeStore for RedisLoginChallengeStore {
    async fn put(&self, challenge: LoginChallenge, ttl_seconds: u64) -> AppAuthResult<()> {
        let key = Self::key(challenge.challenge_id);
        self.redis
            .set_json(&key, &challenge)
            .await
            .map_err(|err| AppAuthError::ServiceUnavailable(err.to_string()))?;
        self.redis
            .expire(&key, Duration::from_secs(ttl_seconds))
            .await
            .map_err(|err| AppAuthError::ServiceUnavailable(err.to_string()))
    }

    async fn get(&self, challenge_id: Uuid) -> AppAuthResult<Option<LoginChallenge>> {
        self.redis
            .get_json(&Self::key(challenge_id))
            .await
            .map_err(|err| AppAuthError::ServiceUnavailable(err.to_string()))
    }

    async fn consume(&self, challenge_id: Uuid) -> AppAuthResult<()> {
        self.redis
            .del(&Self::key(challenge_id))
            .await
            .map_err(|err| AppAuthError::ServiceUnavailable(err.to_string()))?;
        Ok(())
    }
}
