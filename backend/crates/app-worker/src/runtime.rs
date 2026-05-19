use std::{
    panic::AssertUnwindSafe,
    sync::Arc,
    time::{Duration, Instant},
};

use async_nats::jetstream::{AckKind, consumer};
use domain_events::EventEnvelope;
use futures_util::{FutureExt, StreamExt};
use infra_nats::NatsRuntime;
use sqlx::Row;
use tracing::error;
use uuid::Uuid;

use crate::{
    HandlerContext, HandlerError, HandlerRegistry, HandlerResult, WorkerError, WorkerMetrics,
};

#[derive(Debug, Clone)]
pub struct ConsumerRuntimeConfig {
    pub stream_name: String,
    pub consumer_name: String,
    pub max_messages: usize,
}

struct HandlerRunStart {
    terminal: bool,
    attempts: i32,
}

pub async fn run_consumer_loop_once(
    pool: &sqlx::PgPool,
    nats: &NatsRuntime,
    registry: &HandlerRegistry,
    metrics: &Arc<WorkerMetrics>,
    cfg: &ConsumerRuntimeConfig,
) -> Result<usize, WorkerError> {
    let stream = nats
        .jetstream
        .get_stream(&cfg.stream_name)
        .await
        .map_err(|e| WorkerError::Nats(e.to_string()))?;

    let consumer = stream
        .get_consumer::<consumer::pull::Config>(&cfg.consumer_name)
        .await
        .map_err(|e| WorkerError::Nats(e.to_string()))?;

    let mut messages = consumer
        .fetch()
        .max_messages(cfg.max_messages)
        .expires(Duration::from_millis(500))
        .messages()
        .await
        .map_err(|e| WorkerError::Nats(e.to_string()))?;

    let mut processed = 0usize;
    while let Some(next) = messages.next().await {
        let msg = next.map_err(|e| WorkerError::Nats(e.to_string()))?;
        processed += 1;
        WorkerMetrics::inc(&metrics.worker_message_received_total);
        let mut should_retry = false;

        let payload = msg.payload.as_ref();
        let envelope: EventEnvelope = match serde_json::from_slice(payload) {
            Ok(v) => v,
            Err(e) => {
                store_dead_letter(
                    pool,
                    None,
                    msg.subject.as_str(),
                    None,
                    "invalid_payload",
                    "invalid_payload",
                    &serde_json::json!({"raw": String::from_utf8_lossy(payload)}),
                    &e.to_string(),
                )
                .await?;
                msg.ack()
                    .await
                    .map_err(|er| WorkerError::Nats(er.to_string()))?;
                WorkerMetrics::inc(&metrics.worker_message_dead_lettered_total);
                continue;
            }
        };

        let handlers = registry.find_by_subject(&envelope.subject);
        if handlers.is_empty() {
            msg.ack()
                .await
                .map_err(|er| WorkerError::Nats(er.to_string()))?;
            continue;
        }

        for handler in handlers {
            let start_state =
                ensure_handler_run_started(pool, envelope.event_id, handler.name(), &envelope)
                    .await?;
            if start_state.terminal {
                continue;
            }

            let start = Instant::now();
            let fut = AssertUnwindSafe(
                handler.handle(HandlerContext { request_id: None }, envelope.clone()),
            )
            .catch_unwind();

            match fut.await {
                Ok(Ok(HandlerResult::Succeeded(result))) => {
                    mark_handler_succeeded(pool, envelope.event_id, handler.name(), result).await?;
                    WorkerMetrics::inc(&metrics.worker_message_succeeded_total);
                    tracing::info!(
                        event_id=%envelope.event_id,
                        event_type=%envelope.event_type,
                        subject=%envelope.subject,
                        handler_name=handler.name(),
                        correlation_id=?envelope.correlation_id,
                        attempts=start_state.attempts,
                        duration_ms=start.elapsed().as_millis() as u64,
                        "worker handler succeeded"
                    );
                }
                Ok(Ok(HandlerResult::Skipped(reason))) => {
                    mark_handler_skipped(pool, envelope.event_id, handler.name(), &reason).await?;
                    WorkerMetrics::inc(&metrics.worker_message_succeeded_total);
                    tracing::info!(
                        event_id=%envelope.event_id,
                        event_type=%envelope.event_type,
                        subject=%envelope.subject,
                        handler_name=handler.name(),
                        correlation_id=?envelope.correlation_id,
                        attempts=start_state.attempts,
                        duration_ms=start.elapsed().as_millis() as u64,
                        skip_reason=%reason,
                        "worker handler skipped"
                    );
                }
                Ok(Err(HandlerError::Transient(reason))) => {
                    mark_handler_failed(pool, envelope.event_id, handler.name(), &reason).await?;
                    should_retry = true;
                    WorkerMetrics::inc(&metrics.worker_message_failed_total);
                    tracing::warn!(
                        event_id=%envelope.event_id,
                        event_type=%envelope.event_type,
                        subject=%envelope.subject,
                        handler_name=handler.name(),
                        correlation_id=?envelope.correlation_id,
                        attempts=start_state.attempts,
                        duration_ms=start.elapsed().as_millis() as u64,
                        error_kind="transient",
                        error=%reason,
                        "worker handler transient failure"
                    );
                }
                Ok(Err(HandlerError::Permanent(reason))) => {
                    mark_handler_dead_lettered(pool, envelope.event_id, handler.name(), &reason)
                        .await?;
                    store_dead_letter(
                        pool,
                        Some(envelope.event_id),
                        &envelope.subject,
                        Some(&envelope.event_type),
                        "handler_permanent_failure",
                        "permanent",
                        &serde_json::to_value(&envelope)
                            .map_err(|e| WorkerError::Serialization(e.to_string()))?,
                        &reason,
                    )
                    .await?;
                    WorkerMetrics::inc(&metrics.worker_message_dead_lettered_total);
                    tracing::error!(
                        event_id=%envelope.event_id,
                        event_type=%envelope.event_type,
                        subject=%envelope.subject,
                        handler_name=handler.name(),
                        correlation_id=?envelope.correlation_id,
                        attempts=start_state.attempts,
                        duration_ms=start.elapsed().as_millis() as u64,
                        error_kind="permanent",
                        error=%reason,
                        "worker handler permanent failure -> dead lettered"
                    );
                }
                Ok(Err(HandlerError::InvalidPayload(reason))) => {
                    mark_handler_dead_lettered(pool, envelope.event_id, handler.name(), &reason)
                        .await?;
                    store_dead_letter(
                        pool,
                        Some(envelope.event_id),
                        &envelope.subject,
                        Some(&envelope.event_type),
                        "invalid_payload",
                        "invalid_payload",
                        &serde_json::to_value(&envelope)
                            .map_err(|e| WorkerError::Serialization(e.to_string()))?,
                        &reason,
                    )
                    .await?;
                    WorkerMetrics::inc(&metrics.worker_message_dead_lettered_total);
                    tracing::error!(
                        event_id=%envelope.event_id,
                        event_type=%envelope.event_type,
                        subject=%envelope.subject,
                        handler_name=handler.name(),
                        correlation_id=?envelope.correlation_id,
                        attempts=start_state.attempts,
                        duration_ms=start.elapsed().as_millis() as u64,
                        error_kind="invalid_payload",
                        error=%reason,
                        "worker handler invalid payload -> dead lettered"
                    );
                }
                Err(panic) => {
                    let reason = if let Some(s) = panic.downcast_ref::<&str>() {
                        (*s).to_string()
                    } else if let Some(s) = panic.downcast_ref::<String>() {
                        s.clone()
                    } else {
                        "unknown panic".to_string()
                    };
                    error!(handler_name=handler.name(), event_id=%envelope.event_id, error=%reason, "handler panic captured");
                    mark_handler_dead_lettered(pool, envelope.event_id, handler.name(), &reason)
                        .await?;
                    store_dead_letter(
                        pool,
                        Some(envelope.event_id),
                        &envelope.subject,
                        Some(&envelope.event_type),
                        "handler_panic",
                        "panic",
                        &serde_json::to_value(&envelope)
                            .map_err(|e| WorkerError::Serialization(e.to_string()))?,
                        &reason,
                    )
                    .await?;
                    WorkerMetrics::inc(&metrics.worker_message_dead_lettered_total);
                    tracing::error!(
                        event_id=%envelope.event_id,
                        event_type=%envelope.event_type,
                        subject=%envelope.subject,
                        handler_name=handler.name(),
                        correlation_id=?envelope.correlation_id,
                        attempts=start_state.attempts,
                        duration_ms=start.elapsed().as_millis() as u64,
                        error_kind="panic",
                        error=%reason,
                        "worker handler panic -> dead lettered"
                    );
                }
            }
            WorkerMetrics::add(
                &metrics.worker_handler_duration_ms,
                start.elapsed().as_millis() as u64,
            );
        }

        if should_retry {
            msg.ack_with(AckKind::Nak(None))
                .await
                .map_err(|er| WorkerError::Nats(er.to_string()))?;
        } else {
            msg.ack()
                .await
                .map_err(|er| WorkerError::Nats(er.to_string()))?;
        }
    }

    Ok(processed)
}

async fn ensure_handler_run_started(
    pool: &sqlx::PgPool,
    event_id: Uuid,
    handler_name: &str,
    e: &EventEnvelope,
) -> Result<HandlerRunStart, WorkerError> {
    let row = sqlx::query(
        r#"
        INSERT INTO event_handler_runs (
            event_id, handler_name, event_type, subject,
            status, attempts, first_seen_at, last_seen_at, started_at, created_at, updated_at
        ) VALUES ($1, $2, $3, $4, 'processing', 1, now(), now(), now(), now(), now())
        ON CONFLICT (event_id, handler_name)
        DO UPDATE SET
            last_seen_at = now(),
            attempts = CASE WHEN event_handler_runs.status IN ('processing', 'failed')
                        THEN event_handler_runs.attempts + 1
                        ELSE event_handler_runs.attempts
                        END,
            updated_at = now()
        RETURNING status::text, attempts
        "#,
    )
    .bind(event_id)
    .bind(handler_name)
    .bind(&e.event_type)
    .bind(&e.subject)
    .fetch_one(pool)
    .await
    .map_err(|er| WorkerError::Database(er.to_string()))?;

    let status: String = row
        .try_get("status")
        .map_err(|er| WorkerError::Database(er.to_string()))?;
    let attempts: i32 = row
        .try_get("attempts")
        .map_err(|er| WorkerError::Database(er.to_string()))?;

    Ok(HandlerRunStart {
        terminal: matches!(status.as_str(), "succeeded" | "skipped" | "dead_lettered"),
        attempts,
    })
}

async fn mark_handler_succeeded(
    pool: &sqlx::PgPool,
    event_id: Uuid,
    handler_name: &str,
    result: serde_json::Value,
) -> Result<(), WorkerError> {
    sqlx::query(
        "UPDATE event_handler_runs SET status='succeeded', finished_at=now(), last_error=NULL, result=$3, updated_at=now() WHERE event_id=$1 AND handler_name=$2",
    )
    .bind(event_id)
    .bind(handler_name)
    .bind(result)
    .execute(pool)
    .await
    .map_err(|e| WorkerError::Database(e.to_string()))?;
    Ok(())
}

async fn mark_handler_skipped(
    pool: &sqlx::PgPool,
    event_id: Uuid,
    handler_name: &str,
    reason: &str,
) -> Result<(), WorkerError> {
    sqlx::query(
        "UPDATE event_handler_runs SET status='skipped', finished_at=now(), last_error=$3, updated_at=now() WHERE event_id=$1 AND handler_name=$2",
    )
    .bind(event_id)
    .bind(handler_name)
    .bind(reason)
    .execute(pool)
    .await
    .map_err(|e| WorkerError::Database(e.to_string()))?;
    Ok(())
}

async fn mark_handler_failed(
    pool: &sqlx::PgPool,
    event_id: Uuid,
    handler_name: &str,
    reason: &str,
) -> Result<(), WorkerError> {
    sqlx::query(
        "UPDATE event_handler_runs SET status='failed', last_error=$3, updated_at=now() WHERE event_id=$1 AND handler_name=$2",
    )
    .bind(event_id)
    .bind(handler_name)
    .bind(reason)
    .execute(pool)
    .await
    .map_err(|e| WorkerError::Database(e.to_string()))?;
    Ok(())
}

async fn mark_handler_dead_lettered(
    pool: &sqlx::PgPool,
    event_id: Uuid,
    handler_name: &str,
    reason: &str,
) -> Result<(), WorkerError> {
    sqlx::query(
        "UPDATE event_handler_runs SET status='dead_lettered', finished_at=now(), last_error=$3, updated_at=now() WHERE event_id=$1 AND handler_name=$2",
    )
    .bind(event_id)
    .bind(handler_name)
    .bind(reason)
    .execute(pool)
    .await
    .map_err(|e| WorkerError::Database(e.to_string()))?;
    Ok(())
}

async fn store_dead_letter(
    pool: &sqlx::PgPool,
    original_event_id: Option<Uuid>,
    subject: &str,
    event_type: Option<&str>,
    source: &str,
    error_kind: &str,
    payload: &serde_json::Value,
    message: &str,
) -> Result<(), WorkerError> {
    sqlx::query(
        r#"
        INSERT INTO dead_letter_events (
            id, original_event_id, original_subject, original_event_type,
            source, status, payload, metadata, error_message, error_kind,
            created_at, updated_at
        ) VALUES (
            gen_random_uuid(), $1, $2, $3,
            $4::dead_letter_source, 'open', $5, '{}'::jsonb, $6, $7,
            now(), now()
        ) ON CONFLICT DO NOTHING
        RETURNING id
        "#,
    )
    .bind(original_event_id)
    .bind(subject)
    .bind(event_type)
    .bind(source)
    .bind(payload)
    .bind(message)
    .bind(error_kind)
    .fetch_optional(pool)
    .await
    .map_err(|e| WorkerError::Database(e.to_string()))?;

    Ok(())
}
