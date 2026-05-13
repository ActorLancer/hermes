use std::{sync::Arc, time::Instant};

use app_outbox::OutboxEvent;
use domain_events::EventEnvelope;
use infra_nats::{NatsRuntime, publish_event_json};
use infra_outbox_pg::{PgOutboxRepository, relay_backoff};
use tracing::{error, info, warn};

use crate::{WorkerError, WorkerMetrics};

#[derive(Debug, Clone)]
pub struct OutboxRelayConfig {
    pub batch_size: i64,
    pub worker_id: String,
    pub max_attempts: u64,
}

pub async fn run_relay_loop_once(
    repo: &PgOutboxRepository,
    nats: &NatsRuntime,
    metrics: &Arc<WorkerMetrics>,
    config: &OutboxRelayConfig,
) -> Result<usize, WorkerError> {
    let events = repo
        .claim_pending_batch(config.batch_size, &config.worker_id)
        .await
        .map_err(|e| WorkerError::Database(e.to_string()))?;

    WorkerMetrics::add(&metrics.outbox_pending_total, events.len() as u64);

    for event in &events {
        let start = Instant::now();
        let envelope = outbox_to_envelope(event);
        if let Err(err) = envelope.validate() {
            let message = err.to_string();
            repo.mark_discarded_and_dead_letter(event, &message)
                .await
                .map_err(|e| WorkerError::Database(e.to_string()))?;
            WorkerMetrics::inc(&metrics.outbox_publish_failed_total);
            warn!(
                event_id=%event.id,
                event_type=%event.event_type,
                subject=%event.subject,
                attempts=event.attempts,
                correlation_id=?event.correlation_id,
                error_kind="invalid_envelope",
                error=%message,
                "discarding invalid outbox envelope"
            );
            continue;
        }

        match publish_event_json(
            nats,
            &event.subject,
            event.id,
            &serde_json::to_value(&envelope)
                .map_err(|e| WorkerError::Serialization(e.to_string()))?,
        )
        .await
        {
            Ok(ack) => {
                repo.mark_published(event.id)
                    .await
                    .map_err(|e| WorkerError::Database(e.to_string()))?;
                WorkerMetrics::inc(&metrics.outbox_publish_success_total);
                WorkerMetrics::add(
                    &metrics.outbox_publish_duration_ms,
                    start.elapsed().as_millis() as u64,
                );
                info!(
                    event_id=%event.id,
                    event_type=%event.event_type,
                    subject=%event.subject,
                    attempts=event.attempts,
                    correlation_id=?event.correlation_id,
                    stream=%ack.stream,
                    stream_seq=ack.sequence,
                    duration_ms=start.elapsed().as_millis() as u64,
                    "outbox event published"
                );
            }
            Err(err) => {
                let reason = err.to_string();
                let effective_max_attempts = (event.max_attempts as u64).min(config.max_attempts);
                if event.attempts as u64 >= effective_max_attempts {
                    repo.mark_discarded_and_dead_letter(event, &reason)
                        .await
                        .map_err(|e| WorkerError::Database(e.to_string()))?;
                    error!(
                        event_id=%event.id,
                        event_type=%event.event_type,
                        subject=%event.subject,
                        attempts=event.attempts,
                        correlation_id=?event.correlation_id,
                        error_kind="max_attempts_exceeded",
                        error=%reason,
                        "outbox event discarded after max attempts"
                    );
                } else {
                    repo.mark_publish_failed(event.id, &reason, relay_backoff(event.attempts))
                        .await
                        .map_err(|e| WorkerError::Database(e.to_string()))?;
                    warn!(
                        event_id=%event.id,
                        event_type=%event.event_type,
                        subject=%event.subject,
                        attempts=event.attempts,
                        correlation_id=?event.correlation_id,
                        error_kind="nats_publish_failed",
                        error=%reason,
                        "outbox publish failed"
                    );
                }
                WorkerMetrics::inc(&metrics.outbox_publish_failed_total);
            }
        }
    }

    Ok(events.len())
}

fn outbox_to_envelope(event: &OutboxEvent) -> EventEnvelope {
    EventEnvelope {
        event_id: event.id,
        event_type: event.event_type.clone(),
        event_version: event.event_version,
        subject: event.subject.clone(),
        occurred_at: event.occurred_at,
        producer: "outbox-relay".to_string(),
        tenant_id: None,
        actor_user_id: event.actor_user_id,
        correlation_id: event.correlation_id.clone(),
        causation_id: event.causation_id,
        aggregate_type: event.aggregate_type.clone(),
        aggregate_id: event.aggregate_id,
        payload: event.payload.clone(),
        metadata: event.metadata.clone(),
    }
}
