use thiserror::Error;

#[derive(Debug, Error)]
pub enum InfraRedisError {
    #[error("redis config error: {0}")]
    Config(String),

    #[error("redis connect error: {0}")]
    Connect(String),

    #[error("redis pool error: {0}")]
    Pool(String),

    #[error("redis command error: {0}")]
    Command(String),

    #[error("redis serialization error: {0}")]
    Serialization(String),

    #[error("redis is disabled")]
    Disabled,
}

impl From<redis::RedisError> for InfraRedisError {
    fn from(value: redis::RedisError) -> Self {
        Self::Command(value.to_string())
    }
}

impl From<deadpool_redis::PoolError> for InfraRedisError {
    fn from(value: deadpool_redis::PoolError) -> Self {
        Self::Pool(value.to_string())
    }
}

impl From<serde_json::Error> for InfraRedisError {
    fn from(value: serde_json::Error) -> Self {
        Self::Serialization(value.to_string())
    }
}
