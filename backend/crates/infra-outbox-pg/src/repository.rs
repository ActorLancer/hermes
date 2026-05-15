use std::time::Duration;

use app_outbox::{
    DeadLetterSource, NewOutboxEvent, OutboxError, OutboxEvent, OutboxEventStatus,
    OutboxSeaOrmWriter, OutboxWriter,
};
use async_trait::async_trait;
use sea_orm::{ConnectionTrait, DatabaseBackend, Statement, Value as SeaValue};
use serde_json::Value;
use sqlx::{Postgres, Row, Transaction};
use uuid::Uuid;

#[derive(Clone)]
pub struct PgOutboxRepository {
    pool: sqlx::PgPool,
}

#[derive(Debug, Clone)]
pub struct ReplayDlqRequest {
    pub dlq_id: Uuid,
    pub replay_subject: Option<String>,
}

impl PgOutboxRepository {
    pub fn new(pool: sqlx::PgPool) -> Self {
        Self { pool }
    }

    pub async fn list_outbox_by_status(
        &self,
        status: Option<OutboxEventStatus>,
        limit: i64,
    ) -> Result<Vec<OutboxEvent>, OutboxError> {
        let rows = if let Some(status) = status {
            sqlx::query(
                r#"
                SELECT id, event_type, event_version, subject, aggregate_type, aggregate_id,
                       actor_user_id, correlation_id, causation_id, payload, metadata, status::text AS status,
                       attempts, max_attempts, next_attempt_at, occurred_at, created_at
                  FROM outbox_events
                 WHERE status = $1::outbox_event_status
                 ORDER BY created_at DESC
                 LIMIT $2
                "#,
            )
            .bind(outbox_status_as_db(status))
            .bind(limit)
            .fetch_all(&self.pool)
            .await
            .map_err(|e| OutboxError::Database(e.to_string()))?
        } else {
            sqlx::query(
                r#"
                SELECT id, event_type, event_version, subject, aggregate_type, aggregate_id,
                       actor_user_id, correlation_id, causation_id, payload, metadata, status::text AS status,
                       attempts, max_attempts, next_attempt_at, occurred_at, created_at
                  FROM outbox_events
                 ORDER BY created_at DESC
                 LIMIT $1
                "#,
            )
            .bind(limit)
            .fetch_all(&self.pool)
            .await
            .map_err(|e| OutboxError::Database(e.to_string()))?
        };

        rows.into_iter().map(row_to_outbox).collect()
    }

    pub async fn get_outbox_event(&self, id: Uuid) -> Result<Option<OutboxEvent>, OutboxError> {
        let row = sqlx::query(
            r#"
            SELECT id, event_type, event_version, subject, aggregate_type, aggregate_id,
                   actor_user_id, correlation_id, causation_id, payload, metadata, status::text AS status,
                   attempts, max_attempts, next_attempt_at, occurred_at, created_at
              FROM outbox_events
             WHERE id = $1
            "#,
        )
        .bind(id)
        .fetch_optional(&self.pool)
        .await
        .map_err(|e| OutboxError::Database(e.to_string()))?;

        row.map(row_to_outbox).transpose()
    }

    pub async fn claim_pending_batch(
        &self,
        batch_size: i64,
        worker_id: &str,
    ) -> Result<Vec<OutboxEvent>, OutboxError> {
        let rows = sqlx::query(
            r#"
            WITH picked AS (
                SELECT id
                  FROM outbox_events
                 WHERE status IN ('pending', 'publish_failed')
                   AND next_attempt_at <= now()
                   AND attempts < max_attempts
                 ORDER BY created_at ASC
                 LIMIT $1
                 FOR UPDATE SKIP LOCKED
            )
            UPDATE outbox_events o
               SET status = 'publishing',
                   locked_by = $2,
                   locked_at = now(),
                   attempts = attempts + 1,
                   updated_at = now()
              FROM picked
             WHERE o.id = picked.id
            RETURNING o.id, o.event_type, o.event_version, o.subject, o.aggregate_type, o.aggregate_id,
                      o.actor_user_id, o.correlation_id, o.causation_id, o.payload, o.metadata, o.status::text AS status,
                      o.attempts, o.max_attempts, o.next_attempt_at, o.occurred_at, o.created_at
            "#,
        )
        .bind(batch_size)
        .bind(worker_id)
        .fetch_all(&self.pool)
        .await
        .map_err(|e| OutboxError::Database(e.to_string()))?;

        rows.into_iter().map(row_to_outbox).collect()
    }

    pub async fn mark_published(&self, event_id: Uuid) -> Result<(), OutboxError> {
        sqlx::query(
            r#"
            UPDATE outbox_events
               SET status = 'published',
                   published_at = now(),
                   last_error = NULL,
                   locked_by = NULL,
                   locked_at = NULL,
                   updated_at = now()
             WHERE id = $1
            "#,
        )
        .bind(event_id)
        .execute(&self.pool)
        .await
        .map_err(|e| OutboxError::Database(e.to_string()))?;
        Ok(())
    }

    pub async fn mark_publish_failed(
        &self,
        event_id: Uuid,
        err: &str,
        backoff: Duration,
    ) -> Result<(), OutboxError> {
        let secs = i64::try_from(backoff.as_secs()).unwrap_or(1800);
        sqlx::query(
            r#"
            UPDATE outbox_events
               SET status = 'publish_failed',
                   last_error = $2,
                   locked_by = NULL,
                   locked_at = NULL,
                   next_attempt_at = now() + make_interval(secs => $3),
                   updated_at = now()
             WHERE id = $1
            "#,
        )
        .bind(event_id)
        .bind(err)
        .bind(secs)
        .execute(&self.pool)
        .await
        .map_err(|e| OutboxError::Database(e.to_string()))?;
        Ok(())
    }

    pub async fn mark_discarded_and_dead_letter(
        &self,
        event: &OutboxEvent,
        err: &str,
    ) -> Result<(), OutboxError> {
        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(|e| OutboxError::Database(e.to_string()))?;

        sqlx::query(
            r#"
            UPDATE outbox_events
               SET status = 'discarded',
                   last_error = $2,
                   locked_by = NULL,
                   locked_at = NULL,
                   updated_at = now()
             WHERE id = $1
            "#,
        )
        .bind(event.id)
        .bind(err)
        .execute(&mut *tx)
        .await
        .map_err(|e| OutboxError::Database(e.to_string()))?;

        sqlx::query(
            r#"
            INSERT INTO dead_letter_events (
                id, original_event_id, original_subject, original_event_type, source, status,
                payload, metadata, error_message, error_kind, created_at, updated_at
            ) VALUES (
                gen_random_uuid(), $1, $2, $3, $4::dead_letter_source, 'open',
                $5, $6, $7, 'outbox_discarded', now(), now()
            )
            "#,
        )
        .bind(event.id)
        .bind(&event.subject)
        .bind(&event.event_type)
        .bind(dead_letter_source_as_db(
            DeadLetterSource::OutboxMaxAttempts,
        ))
        .bind(&event.payload)
        .bind(&event.metadata)
        .bind(err)
        .execute(&mut *tx)
        .await
        .map_err(|e| OutboxError::Database(e.to_string()))?;

        tx.commit()
            .await
            .map_err(|e| OutboxError::Database(e.to_string()))?;
        Ok(())
    }

    pub async fn list_dlq_by_status(
        &self,
        status: Option<&str>,
        limit: i64,
    ) -> Result<Vec<(Uuid, String, String, String, Value)>, OutboxError> {
        let rows = if let Some(status) = status {
            sqlx::query(
                r#"
                SELECT id, original_subject, source::text, status::text, payload
                  FROM dead_letter_events
                 WHERE status = $1::dead_letter_status
                 ORDER BY created_at DESC
                 LIMIT $2
                "#,
            )
            .bind(status)
            .bind(limit)
            .fetch_all(&self.pool)
            .await
            .map_err(|e| OutboxError::Database(e.to_string()))?
        } else {
            sqlx::query(
                r#"
                SELECT id, original_subject, source::text, status::text, payload
                  FROM dead_letter_events
                 ORDER BY created_at DESC
                 LIMIT $1
                "#,
            )
            .bind(limit)
            .fetch_all(&self.pool)
            .await
            .map_err(|e| OutboxError::Database(e.to_string()))?
        };

        let mut out = Vec::with_capacity(rows.len());
        for r in rows {
            out.push((
                r.try_get("id")
                    .map_err(|e| OutboxError::Database(e.to_string()))?,
                r.try_get("original_subject")
                    .map_err(|e| OutboxError::Database(e.to_string()))?,
                r.try_get("source")
                    .map_err(|e| OutboxError::Database(e.to_string()))?,
                r.try_get("status")
                    .map_err(|e| OutboxError::Database(e.to_string()))?,
                r.try_get("payload")
                    .map_err(|e| OutboxError::Database(e.to_string()))?,
            ));
        }
        Ok(out)
    }

    pub async fn mark_dlq_ignored(&self, dlq_id: Uuid, reason: &str) -> Result<(), OutboxError> {
        sqlx::query(
            r#"
            UPDATE dead_letter_events
               SET status = 'ignored',
                   metadata = COALESCE(metadata, '{}'::jsonb) || jsonb_build_object('ignore_reason', $2),
                   updated_at = now()
             WHERE id = $1
            "#,
        )
        .bind(dlq_id)
        .bind(reason)
        .execute(&self.pool)
        .await
        .map_err(|e| OutboxError::Database(e.to_string()))?;
        Ok(())
    }

    pub async fn mark_dlq_replayed(&self, dlq_id: Uuid) -> Result<(), OutboxError> {
        sqlx::query(
            r#"
            UPDATE dead_letter_events
               SET status = 'replayed',
                   replay_count = replay_count + 1,
                   last_replayed_at = now(),
                   updated_at = now()
             WHERE id = $1 AND status = 'replaying'
            "#,
        )
        .bind(dlq_id)
        .execute(&self.pool)
        .await
        .map_err(|e| OutboxError::Database(e.to_string()))?;
        Ok(())
    }

    pub async fn claim_dlq_for_replay(
        &self,
        dlq_id: Uuid,
    ) -> Result<Option<(String, Value, i32)>, OutboxError> {
        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(|e| OutboxError::Database(e.to_string()))?;
        let row = sqlx::query(
            "SELECT original_subject, payload, replay_count FROM dead_letter_events WHERE id = $1 AND status = 'open' FOR UPDATE",
        )
            .bind(dlq_id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(|e| OutboxError::Database(e.to_string()))?;

        let claimed = row
            .map(|r| {
                let subject: String = r
                    .try_get("original_subject")
                    .map_err(|e| OutboxError::Database(e.to_string()))?;
                let payload: Value = r
                    .try_get("payload")
                    .map_err(|e| OutboxError::Database(e.to_string()))?;
                let replay_count: i32 = r
                    .try_get("replay_count")
                    .map_err(|e| OutboxError::Database(e.to_string()))?;
                Ok((subject, payload, replay_count))
            })
            .transpose()?;

        if claimed.is_some() {
            sqlx::query(
                "UPDATE dead_letter_events SET status='replaying', updated_at=now() WHERE id = $1",
            )
            .bind(dlq_id)
            .execute(&mut *tx)
            .await
            .map_err(|e| OutboxError::Database(e.to_string()))?;
        }

        tx.commit()
            .await
            .map_err(|e| OutboxError::Database(e.to_string()))?;
        Ok(claimed)
    }

    pub async fn mark_dlq_replay_failed(
        &self,
        dlq_id: Uuid,
        reason: &str,
    ) -> Result<(), OutboxError> {
        sqlx::query(
            r#"
            UPDATE dead_letter_events
               SET status = 'open',
                   error_message = $2,
                   updated_at = now()
             WHERE id = $1
            "#,
        )
        .bind(dlq_id)
        .bind(reason)
        .execute(&self.pool)
        .await
        .map_err(|e| OutboxError::Database(e.to_string()))?;
        Ok(())
    }
}

#[async_trait]
impl OutboxWriter for PgOutboxRepository {
    async fn append_in_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        event: NewOutboxEvent,
    ) -> Result<Uuid, OutboxError> {
        validate_new_outbox_event(&event)?;
        let id = Uuid::now_v7();
        sqlx::query(
            r#"
            INSERT INTO outbox_events (
                id, event_type, event_version, subject, aggregate_type, aggregate_id,
                actor_user_id, correlation_id, causation_id, payload, metadata, status,
                attempts, max_attempts, next_attempt_at, occurred_at, created_at, updated_at
            ) VALUES (
                $1, $2, $3, $4, $5, $6,
                $7, $8, $9, $10, $11, 'pending',
                0, 10, now(), now(), now(), now()
            )
            "#,
        )
        .bind(id)
        .bind(event.event_type)
        .bind(event.event_version)
        .bind(event.subject)
        .bind(event.aggregate_type)
        .bind(event.aggregate_id)
        .bind(event.actor_user_id)
        .bind(event.correlation_id)
        .bind(event.causation_id)
        .bind(event.payload)
        .bind(event.metadata)
        .execute(&mut **tx)
        .await
        .map_err(|e| OutboxError::Database(e.to_string()))?;

        Ok(id)
    }
}

#[async_trait]
impl OutboxSeaOrmWriter for PgOutboxRepository {
    async fn append_in_seaorm_tx(
        &self,
        tx: &sea_orm::DatabaseTransaction,
        event: NewOutboxEvent,
    ) -> Result<Uuid, OutboxError> {
        validate_new_outbox_event(&event)?;
        let id = Uuid::now_v7();
        tx.execute(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            r#"
            INSERT INTO outbox_events (
                id, event_type, event_version, subject, aggregate_type, aggregate_id,
                actor_user_id, correlation_id, causation_id, payload, metadata, status,
                attempts, max_attempts, next_attempt_at, occurred_at, created_at, updated_at
            ) VALUES (
                $1, $2, $3, $4, $5, $6,
                $7, $8, $9, $10, $11, 'pending',
                0, 10, now(), now(), now(), now()
            )
            "#,
            vec![
                SeaValue::Uuid(Some(Box::new(id))),
                SeaValue::String(Some(Box::new(event.event_type))),
                SeaValue::Int(Some(event.event_version)),
                SeaValue::String(Some(Box::new(event.subject))),
                SeaValue::String(event.aggregate_type.map(Box::new)),
                SeaValue::Uuid(event.aggregate_id.map(Box::new)),
                SeaValue::Uuid(event.actor_user_id.map(Box::new)),
                SeaValue::String(event.correlation_id.map(Box::new)),
                SeaValue::Uuid(event.causation_id.map(Box::new)),
                SeaValue::Json(Some(Box::new(event.payload))),
                SeaValue::Json(Some(Box::new(event.metadata))),
            ],
        ))
        .await
        .map_err(|e| OutboxError::Database(e.to_string()))?;
        Ok(id)
    }
}

fn validate_new_outbox_event(event: &NewOutboxEvent) -> Result<(), OutboxError> {
    if event.event_type.trim().is_empty() {
        return Err(OutboxError::InvalidInput(
            "event_type must not be empty".to_string(),
        ));
    }
    if event.subject.trim().is_empty() {
        return Err(OutboxError::InvalidInput(
            "subject must not be empty".to_string(),
        ));
    }
    if event.event_version < 1 {
        return Err(OutboxError::InvalidInput(
            "event_version must be >= 1".to_string(),
        ));
    }
    Ok(())
}

fn row_to_outbox(row: sqlx::postgres::PgRow) -> Result<OutboxEvent, OutboxError> {
    let status_str: String = row
        .try_get("status")
        .map_err(|e| OutboxError::Database(e.to_string()))?;
    let status = outbox_status_from_db(&status_str)
        .ok_or_else(|| OutboxError::Internal(format!("unknown outbox status: {status_str}")))?;

    Ok(OutboxEvent {
        id: row
            .try_get("id")
            .map_err(|e| OutboxError::Database(e.to_string()))?,
        event_type: row
            .try_get("event_type")
            .map_err(|e| OutboxError::Database(e.to_string()))?,
        event_version: row
            .try_get("event_version")
            .map_err(|e| OutboxError::Database(e.to_string()))?,
        subject: row
            .try_get("subject")
            .map_err(|e| OutboxError::Database(e.to_string()))?,
        aggregate_type: row
            .try_get("aggregate_type")
            .map_err(|e| OutboxError::Database(e.to_string()))?,
        aggregate_id: row
            .try_get("aggregate_id")
            .map_err(|e| OutboxError::Database(e.to_string()))?,
        actor_user_id: row
            .try_get("actor_user_id")
            .map_err(|e| OutboxError::Database(e.to_string()))?,
        correlation_id: row
            .try_get("correlation_id")
            .map_err(|e| OutboxError::Database(e.to_string()))?,
        causation_id: row
            .try_get("causation_id")
            .map_err(|e| OutboxError::Database(e.to_string()))?,
        payload: row
            .try_get("payload")
            .map_err(|e| OutboxError::Database(e.to_string()))?,
        metadata: row
            .try_get("metadata")
            .map_err(|e| OutboxError::Database(e.to_string()))?,
        status,
        attempts: row
            .try_get("attempts")
            .map_err(|e| OutboxError::Database(e.to_string()))?,
        max_attempts: row
            .try_get("max_attempts")
            .map_err(|e| OutboxError::Database(e.to_string()))?,
        next_attempt_at: row
            .try_get("next_attempt_at")
            .map_err(|e| OutboxError::Database(e.to_string()))?,
        occurred_at: row
            .try_get("occurred_at")
            .map_err(|e| OutboxError::Database(e.to_string()))?,
        created_at: row
            .try_get("created_at")
            .map_err(|e| OutboxError::Database(e.to_string()))?,
    })
}

fn outbox_status_as_db(status: OutboxEventStatus) -> &'static str {
    match status {
        OutboxEventStatus::Pending => "pending",
        OutboxEventStatus::Publishing => "publishing",
        OutboxEventStatus::Published => "published",
        OutboxEventStatus::PublishFailed => "publish_failed",
        OutboxEventStatus::Discarded => "discarded",
    }
}

fn outbox_status_from_db(v: &str) -> Option<OutboxEventStatus> {
    match v {
        "pending" => Some(OutboxEventStatus::Pending),
        "publishing" => Some(OutboxEventStatus::Publishing),
        "published" => Some(OutboxEventStatus::Published),
        "publish_failed" => Some(OutboxEventStatus::PublishFailed),
        "discarded" => Some(OutboxEventStatus::Discarded),
        _ => None,
    }
}

fn dead_letter_source_as_db(source: DeadLetterSource) -> &'static str {
    match source {
        DeadLetterSource::ConsumerMaxDeliver => "consumer_max_deliver",
        DeadLetterSource::HandlerPermanentFailure => "handler_permanent_failure",
        DeadLetterSource::HandlerPanic => "handler_panic",
        DeadLetterSource::InvalidPayload => "invalid_payload",
        DeadLetterSource::Manual => "manual",
        DeadLetterSource::OutboxMaxAttempts => "outbox_max_attempts",
    }
}

pub fn relay_backoff(attempts: i32) -> Duration {
    match attempts {
        i if i <= 1 => Duration::from_secs(10),
        2 => Duration::from_secs(30),
        3 => Duration::from_secs(120),
        4 => Duration::from_secs(300),
        5 => Duration::from_secs(900),
        _ => Duration::from_secs(1800),
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;
    use app_outbox::{OutboxSeaOrmWriter, OutboxWriter};
    use infra_config::AppConfig;
    use infra_db::{connect_database, run_migrations};
    use sea_orm::TransactionTrait;

    #[test]
    fn backoff_progressive() {
        assert_eq!(relay_backoff(1), Duration::from_secs(10));
        assert_eq!(relay_backoff(3), Duration::from_secs(120));
        assert_eq!(relay_backoff(10), Duration::from_secs(1800));
    }

    #[tokio::test]
    async fn outbox_writer_commit_persists_event() {
        let cfg = AppConfig::load().expect("config");
        let db = connect_database(&cfg.database).await.expect("db");
        run_migrations(&db.orm).await.expect("migrations");
        let pool = db.sqlx.clone().expect("sqlx enabled");
        let repo = PgOutboxRepository::new(pool.clone());

        let mut tx = pool.begin().await.expect("begin");
        let id = repo
            .append_in_tx(
                &mut tx,
                NewOutboxEvent {
                    event_type: "test.commit".to_string(),
                    event_version: 1,
                    subject: "hermes.dev.test.commit.v1".to_string(),
                    aggregate_type: None,
                    aggregate_id: None,
                    actor_user_id: None,
                    correlation_id: Some(format!("it-{}", Uuid::now_v7())),
                    causation_id: None,
                    payload: serde_json::json!({"ok":true}),
                    metadata: serde_json::json!({}),
                },
            )
            .await
            .expect("append");
        tx.commit().await.expect("commit");

        let event = repo.get_outbox_event(id).await.expect("query");
        assert!(event.is_some());
    }

    #[tokio::test]
    async fn outbox_writer_rollback_discards_event() {
        let cfg = AppConfig::load().expect("config");
        let db = connect_database(&cfg.database).await.expect("db");
        run_migrations(&db.orm).await.expect("migrations");
        let pool = db.sqlx.clone().expect("sqlx enabled");
        let repo = PgOutboxRepository::new(pool.clone());

        let mut tx = pool.begin().await.expect("begin");
        let id = repo
            .append_in_tx(
                &mut tx,
                NewOutboxEvent {
                    event_type: "test.rollback".to_string(),
                    event_version: 1,
                    subject: "hermes.dev.test.rollback.v1".to_string(),
                    aggregate_type: None,
                    aggregate_id: None,
                    actor_user_id: None,
                    correlation_id: Some(format!("it-{}", Uuid::now_v7())),
                    causation_id: None,
                    payload: serde_json::json!({"ok":false}),
                    metadata: serde_json::json!({}),
                },
            )
            .await
            .expect("append");
        tx.rollback().await.expect("rollback");

        let event = repo.get_outbox_event(id).await.expect("query");
        assert!(event.is_none());
    }

    #[tokio::test]
    async fn seaorm_outbox_writer_commit_persists_event() {
        let cfg = AppConfig::load().expect("config");
        let db = connect_database(&cfg.database).await.expect("db");
        run_migrations(&db.orm).await.expect("migrations");
        let pool = db.sqlx.expect("sqlx enabled");
        let repo = PgOutboxRepository::new(pool.clone());

        let tx = db.orm.begin().await.expect("begin");
        let id = repo
            .append_in_seaorm_tx(
                &tx,
                NewOutboxEvent {
                    event_type: "test.seaorm.commit".to_string(),
                    event_version: 1,
                    subject: "hermes.dev.test.seaorm.commit.v1".to_string(),
                    aggregate_type: None,
                    aggregate_id: None,
                    actor_user_id: None,
                    correlation_id: Some(format!("it-{}", Uuid::now_v7())),
                    causation_id: None,
                    payload: serde_json::json!({"ok":true}),
                    metadata: serde_json::json!({"source":"seaorm"}),
                },
            )
            .await
            .expect("append");
        tx.commit().await.expect("commit");

        let event = repo.get_outbox_event(id).await.expect("query");
        assert!(event.is_some());
    }

    #[tokio::test]
    async fn seaorm_outbox_writer_rollback_discards_event() {
        let cfg = AppConfig::load().expect("config");
        let db = connect_database(&cfg.database).await.expect("db");
        run_migrations(&db.orm).await.expect("migrations");
        let pool = db.sqlx.expect("sqlx enabled");
        let repo = PgOutboxRepository::new(pool.clone());

        let tx = db.orm.begin().await.expect("begin");
        let id = repo
            .append_in_seaorm_tx(
                &tx,
                NewOutboxEvent {
                    event_type: "test.seaorm.rollback".to_string(),
                    event_version: 1,
                    subject: "hermes.dev.test.seaorm.rollback.v1".to_string(),
                    aggregate_type: None,
                    aggregate_id: None,
                    actor_user_id: None,
                    correlation_id: Some(format!("it-{}", Uuid::now_v7())),
                    causation_id: None,
                    payload: serde_json::json!({"ok":false}),
                    metadata: serde_json::json!({"source":"seaorm"}),
                },
            )
            .await
            .expect("append");
        tx.rollback().await.expect("rollback");

        let event = repo.get_outbox_event(id).await.expect("query");
        assert!(event.is_none());
    }

    #[tokio::test]
    async fn claim_pending_batch_uses_skip_locked_between_workers() {
        let cfg = AppConfig::load().expect("config");
        let db = connect_database(&cfg.database).await.expect("db");
        run_migrations(&db.orm).await.expect("migrations");
        let pool = db.sqlx.expect("sqlx enabled");
        let repo = PgOutboxRepository::new(pool.clone());

        for suffix in ["a", "b"] {
            let mut tx = pool.begin().await.expect("begin");
            repo.append_in_tx(
                &mut tx,
                NewOutboxEvent {
                    event_type: format!("test.claim.{suffix}"),
                    event_version: 1,
                    subject: "hermes.dev.test.claim.v1".to_string(),
                    aggregate_type: None,
                    aggregate_id: None,
                    actor_user_id: None,
                    correlation_id: Some(format!("claim-{suffix}-{}", Uuid::now_v7())),
                    causation_id: None,
                    payload: serde_json::json!({ "suffix": suffix }),
                    metadata: serde_json::json!({}),
                },
            )
            .await
            .expect("append");
            tx.commit().await.expect("commit");
        }

        let (r1, r2) = tokio::join!(
            repo.claim_pending_batch(1, "worker-a"),
            repo.claim_pending_batch(1, "worker-b")
        );
        let mut ids = HashSet::new();
        for row in r1
            .expect("worker-a claim should succeed")
            .into_iter()
            .chain(r2.expect("worker-b claim should succeed").into_iter())
        {
            assert!(ids.insert(row.id), "claimed event id should be unique");
        }
        assert_eq!(ids.len(), 2);
    }

    #[tokio::test]
    async fn mark_discarded_creates_dead_letter_record() {
        let cfg = AppConfig::load().expect("config");
        let db = connect_database(&cfg.database).await.expect("db");
        run_migrations(&db.orm).await.expect("migrations");
        let pool = db.sqlx.expect("sqlx enabled");
        let repo = PgOutboxRepository::new(pool.clone());

        let mut tx = pool.begin().await.expect("begin");
        let event_id = repo
            .append_in_tx(
                &mut tx,
                NewOutboxEvent {
                    event_type: "test.dlq".to_string(),
                    event_version: 1,
                    subject: "hermes.dev.test.dlq.v1".to_string(),
                    aggregate_type: None,
                    aggregate_id: None,
                    actor_user_id: None,
                    correlation_id: Some(format!("dlq-{}", Uuid::now_v7())),
                    causation_id: None,
                    payload: serde_json::json!({ "kind": "dlq" }),
                    metadata: serde_json::json!({}),
                },
            )
            .await
            .expect("append");
        tx.commit().await.expect("commit");

        let event = repo
            .get_outbox_event(event_id)
            .await
            .expect("query")
            .expect("event should exist");
        repo.mark_discarded_and_dead_letter(&event, "max attempts reached")
            .await
            .expect("mark discarded should succeed");

        let status: String =
            sqlx::query_scalar("SELECT status::text FROM outbox_events WHERE id = $1")
                .bind(event_id)
                .fetch_one(&pool)
                .await
                .expect("query outbox status");
        assert_eq!(status, "discarded");

        let dlq_count: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM dead_letter_events WHERE original_event_id = $1",
        )
        .bind(event_id)
        .fetch_one(&pool)
        .await
        .expect("query dlq count");
        assert_eq!(dlq_count, 1);
    }

    #[tokio::test]
    async fn claim_dlq_for_replay_allows_only_single_winner() {
        let cfg = AppConfig::load().expect("config");
        let db = connect_database(&cfg.database).await.expect("db");
        run_migrations(&db.orm).await.expect("migrations");
        let pool = db.sqlx.expect("sqlx enabled");
        let repo = PgOutboxRepository::new(pool.clone());

        let mut tx = pool.begin().await.expect("begin");
        let event_id = repo
            .append_in_tx(
                &mut tx,
                NewOutboxEvent {
                    event_type: "test.dlq.replay".to_string(),
                    event_version: 1,
                    subject: "hermes.dev.test.dlq.replay.v1".to_string(),
                    aggregate_type: None,
                    aggregate_id: None,
                    actor_user_id: None,
                    correlation_id: Some(format!("dlq-replay-{}", Uuid::now_v7())),
                    causation_id: None,
                    payload: serde_json::json!({ "kind": "dlq-replay" }),
                    metadata: serde_json::json!({}),
                },
            )
            .await
            .expect("append");
        tx.commit().await.expect("commit");

        let event = repo
            .get_outbox_event(event_id)
            .await
            .expect("query")
            .expect("event should exist");
        repo.mark_discarded_and_dead_letter(&event, "simulate failure")
            .await
            .expect("mark discarded");

        let dlq_id: Uuid = sqlx::query_scalar(
            "SELECT id FROM dead_letter_events WHERE original_event_id = $1 ORDER BY created_at DESC LIMIT 1",
        )
        .bind(event_id)
        .fetch_one(&pool)
        .await
        .expect("query dlq id");

        let (c1, c2) = tokio::join!(
            repo.claim_dlq_for_replay(dlq_id),
            repo.claim_dlq_for_replay(dlq_id)
        );
        let winners = [c1.expect("claim1"), c2.expect("claim2")]
            .into_iter()
            .filter(Option::is_some)
            .count();
        assert_eq!(winners, 1, "only one concurrent claim should win");
    }
}
