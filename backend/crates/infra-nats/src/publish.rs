use async_nats::HeaderMap;
use bytes::Bytes;
use serde_json::Value;
use uuid::Uuid;

use crate::{InfraNatsError, NatsRuntime};

#[derive(Debug, Clone)]
pub struct PublishedMeta {
    pub stream: String,
    pub sequence: u64,
}

pub async fn publish_event_json(
    nats: &NatsRuntime,
    subject: &str,
    event_id: Uuid,
    payload: &Value,
) -> Result<PublishedMeta, InfraNatsError> {
    publish_event_json_with_message_id(nats, subject, &event_id.to_string(), payload).await
}

pub async fn publish_event_json_with_message_id(
    nats: &NatsRuntime,
    subject: &str,
    message_id: &str,
    payload: &Value,
) -> Result<PublishedMeta, InfraNatsError> {
    let data = serde_json::to_vec(payload).map_err(|e| InfraNatsError::Serialize(e.to_string()))?;

    let mut headers = HeaderMap::new();
    headers.insert("Nats-Msg-Id", message_id.to_string());

    let ack = nats
        .jetstream
        .publish_with_headers(subject.to_string(), headers, Bytes::from(data))
        .await
        .map_err(|e| InfraNatsError::Publish(e.to_string()))?
        .await
        .map_err(|e| InfraNatsError::Publish(e.to_string()))?;

    Ok(PublishedMeta {
        stream: ack.stream,
        sequence: ack.sequence,
    })
}
