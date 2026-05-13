#[derive(Debug, thiserror::Error)]
pub enum InfraNatsError {
    #[error("connect nats failed: {0}")]
    Connect(String),
    #[error("jetstream operation failed: {0}")]
    JetStream(String),
    #[error("publish failed: {0}")]
    Publish(String),
    #[error("serialize failed: {0}")]
    Serialize(String),
    #[error("consume failed: {0}")]
    Consume(String),
}
