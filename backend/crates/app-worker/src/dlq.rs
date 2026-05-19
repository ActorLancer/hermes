use std::time::Duration;

use futures_util::StreamExt;
use infra_nats::{NatsRuntime, publish_event_json};
use tokio::time::timeout;
use tracing::{info, warn};
use uuid::Uuid;

use crate::WorkerError;

pub const JS_ADVISORY_SUBJECT: &str = "$JS.EVENT.ADVISORY.CONSUMER.MAX_DELIVERIES.*.*";

pub async fn run_dlq_watcher_once(
    pool: &sqlx::PgPool,
    nats: &NatsRuntime,
    environment: &str,
    sub: &mut async_nats::Subscriber,
    timeout_ms: u64,
) -> Result<u64, WorkerError> {
    let recv = timeout(Duration::from_millis(timeout_ms), sub.next()).await;
    let Some(msg) = (match recv {
        Ok(next) => next,
        Err(_) => return Ok(0),
    }) else {
        return Ok(0);
    };

    process_advisory_message(pool, nats, environment, &msg.payload).await?;
    Ok(1)
}

async fn process_advisory_message(
    pool: &sqlx::PgPool,
    nats: &NatsRuntime,
    environment: &str,
    payload: &[u8],
) -> Result<(), WorkerError> {
    let advisory: serde_json::Value =
        serde_json::from_slice(payload).map_err(|e| WorkerError::Serialization(e.to_string()))?;

    let stream = advisory
        .get("stream")
        .and_then(|v| v.as_str())
        .unwrap_or_default();
    let consumer = advisory
        .get("consumer")
        .and_then(|v| v.as_str())
        .unwrap_or_default();
    let stream_seq = advisory
        .get("stream_seq")
        .and_then(|v| v.as_u64())
        .unwrap_or_default();
    let deliveries = advisory
        .get("deliveries")
        .and_then(|v| v.as_i64())
        .unwrap_or_default();

    if stream.is_empty() || consumer.is_empty() || stream_seq == 0 {
        warn!(
            advisory=%advisory,
            error_kind="invalid_advisory_payload",
            "invalid max deliveries advisory payload"
        );
        return Ok(());
    }

    let stream_handle = nats
        .jetstream
        .get_stream(stream)
        .await
        .map_err(|e| WorkerError::Nats(e.to_string()))?;
    let original = stream_handle
        .direct_get(stream_seq)
        .await
        .map_err(|e| WorkerError::Nats(e.to_string()))?;

    let original_subject = original.subject.to_string();
    let original_payload: serde_json::Value = serde_json::from_slice(&original.payload)
        .unwrap_or_else(|_| serde_json::json!({"raw": String::from_utf8_lossy(&original.payload)}));
    let event_id = original_payload.get("event_id").and_then(|v| v.as_str());
    let event_type = original_payload.get("event_type").and_then(|v| v.as_str());
    let correlation_id = original_payload
        .get("correlation_id")
        .and_then(|v| v.as_str());

    let metadata = serde_json::json!({
        "advisory": advisory,
        "stream_time": original.time.to_string(),
        "sequence": original.sequence,
    });

    sqlx::query(
        r#"
        INSERT INTO dead_letter_events (
            id,
            original_event_id,
            original_subject,
            original_event_type,
            original_stream,
            original_consumer,
            original_stream_seq,
            source,
            status,
            payload,
            metadata,
            deliveries,
            error_kind,
            created_at,
            updated_at
        ) VALUES (
            gen_random_uuid(),
            NULL,
            $1,
            NULL,
            $2,
            $3,
            $4,
            'consumer_max_deliver',
            'open',
            $5,
            $6,
            $7,
            'max_deliver',
            now(),
            now()
        )
        ON CONFLICT (original_stream, original_consumer, original_stream_seq) DO NOTHING
        RETURNING id
        "#,
    )
    .bind(&original_subject)
    .bind(stream)
    .bind(consumer)
    .bind(stream_seq as i64)
    .bind(original_payload.clone())
    .bind(metadata)
    .bind(deliveries)
    .fetch_optional(pool)
    .await
    .map_err(|e| WorkerError::Database(e.to_string()))?;

    let dlq_subject = format!("hermes.{environment}.dlq.{consumer}");
    publish_event_json(nats, &dlq_subject, Uuid::now_v7(), &original_payload)
        .await
        .map_err(|e| WorkerError::Nats(e.to_string()))?;

    info!(
        stream=%stream,
        consumer=%consumer,
        stream_seq,
        deliveries,
        event_id=?event_id,
        event_type=?event_type,
        correlation_id=?correlation_id,
        error_kind="consumer_max_deliver",
        original_subject=%original_subject,
        "dlq advisory processed and original event stored"
    );
    Ok(())
}
