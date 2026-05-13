#[derive(Debug, thiserror::Error)]
pub enum WorkerError {
    #[error("database error: {0}")]
    Database(String),
    #[error("nats error: {0}")]
    Nats(String),
    #[error("serialization error: {0}")]
    Serialization(String),
    #[error("handler error: {0}")]
    Handler(String),
    #[error("internal error: {0}")]
    Internal(String),
}
