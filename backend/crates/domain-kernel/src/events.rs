use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use crate::{DomainError, DomainResult, Timestamp, now_utc};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DomainEvent {
    pub event_id: Uuid,
    pub event_type: String,
    pub occurred_at: Timestamp,
    pub payload: Value,
    pub metadata: Value,
}

impl DomainEvent {
    pub fn new(event_type: impl Into<String>, payload: Value) -> DomainResult<Self> {
        let event_type = event_type.into();
        if event_type.trim().is_empty() {
            return Err(DomainError::Validation {
                field: "event_type",
                code: "blank",
                message: "event_type must not be blank".to_string(),
            });
        }
        Ok(Self {
            event_id: Uuid::now_v7(),
            event_type,
            occurred_at: now_utc(),
            payload,
            metadata: Value::Object(serde_json::Map::new()),
        })
    }

    pub fn with_metadata(mut self, metadata: Value) -> Self {
        self.metadata = metadata;
        self
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::DomainEvent;

    #[test]
    fn event_requires_non_blank_type() {
        let err = DomainEvent::new("   ", json!({})).expect_err("blank should fail");
        assert!(err.to_string().contains("event_type"));
    }

    #[test]
    fn event_has_id_and_payload() {
        let evt = DomainEvent::new("asset.created", json!({"id":1}))
            .expect("event should be constructed");
        assert!(!evt.event_id.is_nil());
        assert_eq!(evt.payload["id"], 1);
    }
}
