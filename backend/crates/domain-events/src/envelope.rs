use serde::{Deserialize, Serialize};
use serde_json::Value;
use time::OffsetDateTime;
use uuid::Uuid;

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum EventEnvelopeError {
    #[error("event_type must not be empty")]
    EmptyEventType,
    #[error("subject must not be empty")]
    EmptySubject,
    #[error("event_version must be >= 1")]
    InvalidEventVersion,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct EventEnvelope {
    pub event_id: Uuid,
    pub event_type: String,
    pub event_version: i32,
    pub subject: String,
    pub occurred_at: OffsetDateTime,
    pub producer: String,
    pub tenant_id: Option<Uuid>,
    pub actor_user_id: Option<Uuid>,
    pub correlation_id: Option<String>,
    pub causation_id: Option<Uuid>,
    pub aggregate_type: Option<String>,
    pub aggregate_id: Option<Uuid>,
    pub payload: Value,
    pub metadata: Value,
}

impl EventEnvelope {
    pub fn validate(&self) -> Result<(), EventEnvelopeError> {
        if self.event_type.trim().is_empty() {
            return Err(EventEnvelopeError::EmptyEventType);
        }
        if self.subject.trim().is_empty() {
            return Err(EventEnvelopeError::EmptySubject);
        }
        if self.event_version < 1 {
            return Err(EventEnvelopeError::InvalidEventVersion);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> EventEnvelope {
        EventEnvelope {
            event_id: Uuid::now_v7(),
            event_type: "email.send.requested".to_string(),
            event_version: 1,
            subject: "hermes.dev.email.send.v1".to_string(),
            occurred_at: OffsetDateTime::now_utc(),
            producer: "api-server".to_string(),
            tenant_id: None,
            actor_user_id: Some(Uuid::now_v7()),
            correlation_id: Some("req-1".to_string()),
            causation_id: None,
            aggregate_type: Some("user".to_string()),
            aggregate_id: Some(Uuid::now_v7()),
            payload: serde_json::json!({"to":"a@b.com"}),
            metadata: serde_json::json!({"schema":"v1"}),
        }
    }

    #[test]
    fn json_roundtrip() {
        let original = sample();
        let s = serde_json::to_string(&original).expect("serialize");
        let decoded: EventEnvelope = serde_json::from_str(&s).expect("deserialize");
        assert_eq!(decoded, original);
    }

    #[test]
    fn validate_rejects_invalid_values() {
        let mut e = sample();
        e.event_type.clear();
        assert!(matches!(
            e.validate(),
            Err(EventEnvelopeError::EmptyEventType)
        ));

        let mut e = sample();
        e.subject.clear();
        assert!(matches!(
            e.validate(),
            Err(EventEnvelopeError::EmptySubject)
        ));

        let mut e = sample();
        e.event_version = 0;
        assert!(matches!(
            e.validate(),
            Err(EventEnvelopeError::InvalidEventVersion)
        ));
    }
}
