use serde::{Deserialize, Serialize};
use serde_json::Value;
use time::OffsetDateTime;
use uuid::Uuid;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum OutboxEventStatus {
    Pending,
    Publishing,
    Published,
    PublishFailed,
    Discarded,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum DeadLetterSource {
    ConsumerMaxDeliver,
    HandlerPermanentFailure,
    HandlerPanic,
    InvalidPayload,
    OutboxMaxAttempts,
    Manual,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum DeadLetterStatus {
    Open,
    Replaying,
    Replayed,
    Ignored,
    Resolved,
}

#[derive(Debug, Clone)]
pub struct NewOutboxEvent {
    pub event_type: String,
    pub event_version: i32,
    pub subject: String,
    pub aggregate_type: Option<String>,
    pub aggregate_id: Option<Uuid>,
    pub actor_user_id: Option<Uuid>,
    pub correlation_id: Option<String>,
    pub causation_id: Option<Uuid>,
    pub payload: Value,
    pub metadata: Value,
}

#[derive(Debug, Clone)]
pub struct OutboxEvent {
    pub id: Uuid,
    pub event_type: String,
    pub event_version: i32,
    pub subject: String,
    pub aggregate_type: Option<String>,
    pub aggregate_id: Option<Uuid>,
    pub actor_user_id: Option<Uuid>,
    pub correlation_id: Option<String>,
    pub causation_id: Option<Uuid>,
    pub payload: Value,
    pub metadata: Value,
    pub status: OutboxEventStatus,
    pub attempts: i32,
    pub max_attempts: i32,
    pub next_attempt_at: OffsetDateTime,
    pub occurred_at: OffsetDateTime,
    pub created_at: OffsetDateTime,
}
