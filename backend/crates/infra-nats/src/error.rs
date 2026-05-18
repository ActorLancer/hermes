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
    #[error("drain failed: {0}")]
    Drain(String),
}

#[cfg(test)]
mod tests {
    use super::InfraNatsError;

    #[test]
    fn display_messages_include_error_kind() {
        let cases = [
            InfraNatsError::Connect("x".to_string()),
            InfraNatsError::JetStream("x".to_string()),
            InfraNatsError::Publish("x".to_string()),
            InfraNatsError::Serialize("x".to_string()),
            InfraNatsError::Consume("x".to_string()),
            InfraNatsError::Drain("x".to_string()),
        ];
        for err in cases {
            let rendered = err.to_string();
            assert!(rendered.contains("failed"));
            assert!(rendered.ends_with(": x"));
        }
    }
}
