use std::{sync::Arc, time::Duration};

use app_auth::Mailer;
use app_worker::{EventHandler, HandlerContext, HandlerError, HandlerResult};
use async_trait::async_trait;
use domain_events::EventEnvelope;
use infra_redis::RedisState;
use serde::Deserialize;
use sqlx::Row;
use uuid::Uuid;

#[derive(Debug, Deserialize)]
struct ReviewEventPayload {
    review_request_id: Uuid,
    asset_id: Uuid,
    asset_version_id: Uuid,
    seller_id: Option<Uuid>,
    status: String,
    decision_reason: Option<String>,
    review_round: i32,
}

#[derive(Debug, Clone)]
struct Recipient {
    user_id: Uuid,
    role: String,
    email: String,
    display_name: Option<String>,
    in_app_enabled: bool,
    email_enabled: bool,
}

fn review_email_idempotency_key(
    review_request_id: Uuid,
    status: &str,
    template_key: &str,
    recipient_user_id: Uuid,
) -> String {
    format!("review:{review_request_id}:{status}:{template_key}:{recipient_user_id}")
}

fn decision_template(status: &str) -> Option<(&'static str, &'static str)> {
    match status {
        "approved" => Some((
            "asset.review.approved",
            "asset_review_approved.seller.zh-CN",
        )),
        "rejected" => Some((
            "asset.review.rejected",
            "asset_review_rejected.seller.zh-CN",
        )),
        "changes_requested" => Some((
            "asset.review.changes_requested",
            "asset_review_changes_requested.seller.zh-CN",
        )),
        _ => None,
    }
}

fn next_email_retry_state(attempts: i32, max_attempts: i32) -> (&'static str, i64, bool) {
    let next_attempts = attempts + 1;
    let permanent = next_attempts >= max_attempts;
    let status = if permanent {
        "failed"
    } else {
        "retry_scheduled"
    };
    let exp = (next_attempts - 1).clamp(0, 8) as u32;
    let backoff_seconds = 30_i64 * (2_i64.pow(exp));
    (status, backoff_seconds, permanent)
}

fn parse_email_outbox_id(payload: &serde_json::Value) -> Option<Uuid> {
    payload
        .get("email_outbox_id")
        .and_then(|v| v.as_str())
        .and_then(|v| Uuid::parse_str(v).ok())
}

fn should_create_in_app(recipient: &Recipient) -> bool {
    recipient.in_app_enabled
}

fn should_queue_review_email(recipient: &Recipient) -> bool {
    recipient.email_enabled
}

pub struct ReviewNotificationHandler {
    pool: sqlx::PgPool,
    env: String,
    redis: Option<Arc<RedisState>>,
}

impl ReviewNotificationHandler {
    pub fn new(pool: sqlx::PgPool, env: String, redis: Option<Arc<RedisState>>) -> Self {
        Self { pool, env, redis }
    }

    async fn load_asset_title(&self, asset_id: Uuid) -> Result<String, HandlerError> {
        sqlx::query_scalar("SELECT title FROM data_assets WHERE id=$1")
            .bind(asset_id)
            .fetch_optional(&self.pool)
            .await
            .map_err(|e| HandlerError::Transient(e.to_string()))?
            .ok_or_else(|| HandlerError::InvalidPayload("asset not found".to_string()))
    }

    async fn load_admin_recipients(&self) -> Result<Vec<Recipient>, HandlerError> {
        let rows = sqlx::query(
            r#"
            SELECT u.id, u.role, u.email, u.display_name,
                   COALESCE(p.asset_review_in_app_enabled, true) AS in_app_enabled,
                   COALESCE(p.asset_review_email_enabled, true) AS email_enabled
            FROM users u
            LEFT JOIN notification_preferences p ON p.user_id = u.id
            WHERE u.role = 'admin' AND u.status = 'active' AND u.deleted_at IS NULL
            "#,
        )
        .fetch_all(&self.pool)
        .await
        .map_err(|e| HandlerError::Transient(e.to_string()))?;
        let mut out = Vec::with_capacity(rows.len());
        for row in rows {
            out.push(Recipient {
                user_id: row
                    .try_get("id")
                    .map_err(|e| HandlerError::Transient(e.to_string()))?,
                role: row
                    .try_get("role")
                    .map_err(|e| HandlerError::Transient(e.to_string()))?,
                email: row
                    .try_get("email")
                    .map_err(|e| HandlerError::Transient(e.to_string()))?,
                display_name: row
                    .try_get("display_name")
                    .map_err(|e| HandlerError::Transient(e.to_string()))?,
                in_app_enabled: row
                    .try_get("in_app_enabled")
                    .map_err(|e| HandlerError::Transient(e.to_string()))?,
                email_enabled: row
                    .try_get("email_enabled")
                    .map_err(|e| HandlerError::Transient(e.to_string()))?,
            });
        }
        Ok(out)
    }

    async fn load_user_recipient(&self, user_id: Uuid) -> Result<Option<Recipient>, HandlerError> {
        let row = sqlx::query(
            r#"
            SELECT u.id, u.role, u.email, u.display_name,
                   COALESCE(p.asset_review_in_app_enabled, true) AS in_app_enabled,
                   COALESCE(p.asset_review_email_enabled, true) AS email_enabled
            FROM users u
            LEFT JOIN notification_preferences p ON p.user_id = u.id
            WHERE u.id = $1 AND u.status = 'active' AND u.deleted_at IS NULL
            LIMIT 1
            "#,
        )
        .bind(user_id)
        .fetch_optional(&self.pool)
        .await
        .map_err(|e| HandlerError::Transient(e.to_string()))?;
        let Some(row) = row else {
            return Ok(None);
        };
        Ok(Some(Recipient {
            user_id: row
                .try_get("id")
                .map_err(|e| HandlerError::Transient(e.to_string()))?,
            role: row
                .try_get("role")
                .map_err(|e| HandlerError::Transient(e.to_string()))?,
            email: row
                .try_get("email")
                .map_err(|e| HandlerError::Transient(e.to_string()))?,
            display_name: row
                .try_get("display_name")
                .map_err(|e| HandlerError::Transient(e.to_string()))?,
            in_app_enabled: row
                .try_get("in_app_enabled")
                .map_err(|e| HandlerError::Transient(e.to_string()))?,
            email_enabled: row
                .try_get("email_enabled")
                .map_err(|e| HandlerError::Transient(e.to_string()))?,
        }))
    }

    async fn insert_notification(
        &self,
        recipient: &Recipient,
        notification_type: &str,
        title: &str,
        body: &str,
        payload: serde_json::Value,
        related_resource_id: Uuid,
    ) -> Result<(), HandlerError> {
        if !should_create_in_app(recipient) {
            return Ok(());
        }
        sqlx::query(
            r#"
            INSERT INTO notifications (
                id, user_id, notification_type, title, body, status, payload,
                related_resource_type, related_resource_id, created_at
            ) VALUES ($1, $2, $3, $4, $5, 'unread', $6, 'asset_review', $7, NOW())
            ON CONFLICT (user_id, notification_type, related_resource_type, related_resource_id)
            WHERE related_resource_type = 'asset_review' AND related_resource_id IS NOT NULL
            DO NOTHING
            "#,
        )
        .bind(Uuid::now_v7())
        .bind(recipient.user_id)
        .bind(notification_type)
        .bind(title)
        .bind(body)
        .bind(payload)
        .bind(related_resource_id)
        .execute(&self.pool)
        .await
        .map_err(|e| HandlerError::Transient(e.to_string()))?;
        if let Some(redis) = &self.redis {
            let cache_key = format!("notification:unread_count:{}", recipient.user_id);
            let _ = redis.del(&cache_key).await;
        }
        Ok(())
    }

    async fn enqueue_email(
        &self,
        envelope: &EventEnvelope,
        recipient: &Recipient,
        payload: &ReviewEventPayload,
        template_key: &str,
        subject: &str,
        template_payload: serde_json::Value,
    ) -> Result<(), HandlerError> {
        if !should_queue_review_email(recipient) {
            return Ok(());
        }
        let idempotency_key = review_email_idempotency_key(
            payload.review_request_id,
            &payload.status,
            template_key,
            recipient.user_id,
        );
        let row = sqlx::query(
            r#"
            INSERT INTO email_outbox (
                id, recipient_user_id, to_email, to_name, template_key, locale, subject,
                template_payload, status, attempts, max_attempts, next_attempt_at,
                idempotency_key, created_at, updated_at
            )
            VALUES (
                $1, $2, $3, $4, $5, 'zh-CN', $6,
                $7, 'pending', 0, 5, NOW(),
                $8, NOW(), NOW()
            )
            ON CONFLICT (idempotency_key) DO NOTHING
            RETURNING id
            "#,
        )
        .bind(Uuid::now_v7())
        .bind(recipient.user_id)
        .bind(&recipient.email)
        .bind(recipient.display_name.clone())
        .bind(template_key)
        .bind(subject)
        .bind(template_payload)
        .bind(&idempotency_key)
        .fetch_optional(&self.pool)
        .await
        .map_err(|e| HandlerError::Transient(e.to_string()))?;

        let Some(row) = row else {
            return Ok(());
        };
        let email_outbox_id: Uuid = row
            .try_get("id")
            .map_err(|e| HandlerError::Transient(e.to_string()))?;
        let audit_payload = serde_json::json!({
            "asset_id": payload.asset_id,
            "asset_version_id": payload.asset_version_id,
            "review_request_id": payload.review_request_id,
            "to_user_id": recipient.user_id,
            "to_email": recipient.email,
            "template_key": template_key,
            "actor_id": envelope.actor_user_id
        });
        let audit_hash = format!(
            "{}:{}:{}",
            payload.review_request_id, recipient.user_id, "notification.email.queued"
        );
        sqlx::query(
            r#"
            INSERT INTO audit_logs (
                id, actor_user_id, actor_role, action, resource_type, resource_id,
                request_id, correlation_id, payload, event_hash, created_at
            ) VALUES (
                $1, $2, $3, 'notification.email.queued', 'asset_review', $4,
                $5, $6, $7, $8, NOW()
            )
            ON CONFLICT (event_hash) DO NOTHING
            RETURNING id
            "#,
        )
        .bind(Uuid::now_v7())
        .bind(envelope.actor_user_id)
        .bind(&recipient.role)
        .bind(payload.review_request_id)
        .bind(Option::<String>::None)
        .bind(envelope.correlation_id.clone())
        .bind(audit_payload)
        .bind(audit_hash)
        .fetch_optional(&self.pool)
        .await
        .map_err(|e| HandlerError::Transient(e.to_string()))?;

        let subject_name = format!("hermes.{}.email.send.v1", self.env);
        let outbox_payload = serde_json::json!({
            "email_outbox_id": email_outbox_id,
            "idempotency_key": idempotency_key
        });
        sqlx::query(
            r#"
            INSERT INTO outbox_events (
                id, event_type, event_version, subject, aggregate_type, aggregate_id, actor_user_id,
                correlation_id, causation_id, payload, metadata, status, max_attempts, next_attempt_at, occurred_at, created_at, updated_at
            ) VALUES (
                $1, 'email.send.v1', 1, $2, 'email_outbox', $3, $4,
                $5, $6, $7, '{}'::jsonb, 'pending', 10, NOW(), NOW(), NOW(), NOW()
            )
            "#,
        )
        .bind(Uuid::now_v7())
        .bind(subject_name)
        .bind(email_outbox_id)
        .bind(envelope.actor_user_id)
        .bind(envelope.correlation_id.clone())
        .bind(envelope.event_id)
        .bind(outbox_payload)
        .execute(&self.pool)
        .await
        .map_err(|e| HandlerError::Transient(e.to_string()))?;
        Ok(())
    }
}

#[async_trait]
impl EventHandler for ReviewNotificationHandler {
    fn name(&self) -> &'static str {
        "review-notification"
    }

    fn interested_subjects(&self) -> &'static [&'static str] {
        &["hermes.*.asset.review.>"]
    }

    async fn handle(
        &self,
        _ctx: HandlerContext,
        event: EventEnvelope,
    ) -> Result<HandlerResult, HandlerError> {
        let payload: ReviewEventPayload = serde_json::from_value(event.payload.clone())
            .map_err(|e| HandlerError::InvalidPayload(e.to_string()))?;
        let asset_title = self.load_asset_title(payload.asset_id).await?;

        match payload.status.as_str() {
            "pending_review" => {
                let recipients = self.load_admin_recipients().await?;
                for recipient in recipients {
                    let title = format!("新资产待审核：{}", asset_title);
                    let body = format!(
                        "资产 {} 已提交审核（轮次 {}）",
                        payload.asset_id, payload.review_round
                    );
                    self.insert_notification(
                        &recipient,
                        "asset.review.requested",
                        &title,
                        &body,
                        serde_json::json!({
                            "review_request_id": payload.review_request_id,
                            "asset_id": payload.asset_id,
                            "asset_version_id": payload.asset_version_id,
                            "status": payload.status,
                        }),
                        payload.review_request_id,
                    )
                    .await?;
                    self.enqueue_email(
                        &event,
                        &recipient,
                        &payload,
                        "asset_review_requested.admin.zh-CN",
                        &title,
                        serde_json::json!({
                            "asset_title": asset_title,
                            "asset_id": payload.asset_id,
                            "asset_version_id": payload.asset_version_id,
                            "review_round": payload.review_round
                        }),
                    )
                    .await?;
                }
            }
            "approved" | "rejected" | "changes_requested" => {
                let Some(seller_id) = payload.seller_id else {
                    return Err(HandlerError::InvalidPayload(
                        "seller_id is required for decision events".to_string(),
                    ));
                };
                let Some(recipient) = self.load_user_recipient(seller_id).await? else {
                    return Ok(HandlerResult::Skipped("seller not found".to_string()));
                };
                let Some((notification_type, template_key)) = decision_template(&payload.status)
                else {
                    return Ok(HandlerResult::Skipped(format!(
                        "unsupported review status: {}",
                        payload.status
                    )));
                };
                let (title, body) = match payload.status.as_str() {
                    "approved" => (
                        format!("资产审核通过：{}", asset_title),
                        format!("资产 {} 已通过审核", payload.asset_id),
                    ),
                    "rejected" => (
                        format!("资产审核未通过：{}", asset_title),
                        format!(
                            "资产 {} 被拒绝，原因：{}",
                            payload.asset_id,
                            payload.decision_reason.clone().unwrap_or_default()
                        ),
                    ),
                    _ => (
                        format!("资产需修改：{}", asset_title),
                        format!(
                            "资产 {} 需修改后重提，说明：{}",
                            payload.asset_id,
                            payload.decision_reason.clone().unwrap_or_default()
                        ),
                    ),
                };
                self.insert_notification(
                    &recipient,
                    notification_type,
                    &title,
                    &body,
                    serde_json::json!({
                        "review_request_id": payload.review_request_id,
                        "asset_id": payload.asset_id,
                        "asset_version_id": payload.asset_version_id,
                        "status": payload.status,
                        "decision_reason": payload.decision_reason,
                        "review_round": payload.review_round
                    }),
                    payload.review_request_id,
                )
                .await?;
                self.enqueue_email(
                    &event,
                    &recipient,
                    &payload,
                    template_key,
                    &title,
                    serde_json::json!({
                        "asset_title": asset_title,
                        "asset_id": payload.asset_id,
                        "asset_version_id": payload.asset_version_id,
                        "review_round": payload.review_round,
                        "decision_reason": payload.decision_reason,
                    }),
                )
                .await?;
            }
            other => {
                return Ok(HandlerResult::Skipped(format!(
                    "unsupported review status: {other}"
                )));
            }
        }

        Ok(HandlerResult::Succeeded(
            serde_json::json!({"status":"ok","review_request_id": payload.review_request_id}),
        ))
    }
}

#[derive(Clone)]
pub struct EmailOutboxDispatcher {
    pool: sqlx::PgPool,
    mailer: Arc<dyn Mailer>,
    redis: Option<Arc<RedisState>>,
}

impl EmailOutboxDispatcher {
    pub fn new(
        pool: sqlx::PgPool,
        mailer: Arc<dyn Mailer>,
        redis: Option<Arc<RedisState>>,
    ) -> Self {
        Self {
            pool,
            mailer,
            redis,
        }
    }

    async fn process_email_outbox_id(
        &self,
        email_outbox_id: Uuid,
        correlation_id: Option<String>,
    ) -> Result<(), HandlerError> {
        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(|e| HandlerError::Transient(e.to_string()))?;
        let row = sqlx::query(
            r#"
            SELECT id, recipient_user_id, to_email, to_name, template_key, template_payload,
                   status, attempts, max_attempts, idempotency_key
            FROM email_outbox
            WHERE id=$1
            FOR UPDATE
            "#,
        )
        .bind(email_outbox_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|e| HandlerError::Transient(e.to_string()))?;
        let Some(row) = row else {
            tx.commit()
                .await
                .map_err(|e| HandlerError::Transient(e.to_string()))?;
            return Ok(());
        };

        let status: String = row
            .try_get("status")
            .map_err(|e| HandlerError::Transient(e.to_string()))?;
        if matches!(status.as_str(), "sent" | "cancelled" | "failed") {
            tx.commit()
                .await
                .map_err(|e| HandlerError::Transient(e.to_string()))?;
            return Ok(());
        }

        let attempts: i32 = row
            .try_get("attempts")
            .map_err(|e| HandlerError::Transient(e.to_string()))?;
        let max_attempts: i32 = row
            .try_get("max_attempts")
            .map_err(|e| HandlerError::Transient(e.to_string()))?;
        let to_email: String = row
            .try_get("to_email")
            .map_err(|e| HandlerError::Transient(e.to_string()))?;
        let template_key: String = row
            .try_get("template_key")
            .map_err(|e| HandlerError::Transient(e.to_string()))?;
        let template_payload: serde_json::Value = row
            .try_get("template_payload")
            .map_err(|e| HandlerError::Transient(e.to_string()))?;
        let idempotency_key: String = row
            .try_get("idempotency_key")
            .map_err(|e| HandlerError::Transient(e.to_string()))?;
        let recipient_user_id: Option<Uuid> = row
            .try_get("recipient_user_id")
            .map_err(|e| HandlerError::Transient(e.to_string()))?;

        sqlx::query(
            "UPDATE email_outbox SET status='sending', attempts=attempts+1, updated_at=NOW() WHERE id=$1",
        )
        .bind(email_outbox_id)
        .execute(&mut *tx)
        .await
        .map_err(|e| HandlerError::Transient(e.to_string()))?;
        tx.commit()
            .await
            .map_err(|e| HandlerError::Transient(e.to_string()))?;

        let send_result = self
            .mailer
            .send_template_email(&to_email, &template_key, template_payload.clone())
            .await;

        match send_result {
            Ok(()) => {
                sqlx::query(
                    "UPDATE email_outbox SET status='sent', sent_at=NOW(), updated_at=NOW(), last_error=NULL WHERE id=$1",
                )
                .bind(email_outbox_id)
                .execute(&self.pool)
                .await
                .map_err(|e| HandlerError::Transient(e.to_string()))?;
                if let Some(redis) = &self.redis {
                    let dedupe_key = format!("mail:dedupe:{idempotency_key}");
                    let _ = redis
                        .set_string_ex(&dedupe_key, "1", Duration::from_secs(30 * 24 * 3600))
                        .await;
                }
                let audit_hash = format!("{}:{}", email_outbox_id, "notification.email.sent");
                sqlx::query(
                    r#"
                    INSERT INTO audit_logs (
                        id, actor_user_id, actor_role, action, resource_type, resource_id,
                        request_id, correlation_id, payload, event_hash, created_at
                    ) VALUES (
                        $1, $2, 'system', 'notification.email.sent', 'email_outbox', $3,
                        NULL, $4, $5, $6, NOW()
                    )
                    ON CONFLICT (event_hash) DO NOTHING
                    RETURNING id
                    "#,
                )
                .bind(Uuid::now_v7())
                .bind(recipient_user_id)
                .bind(email_outbox_id)
                .bind(correlation_id)
                .bind(serde_json::json!({
                    "email_outbox_id": email_outbox_id,
                    "to_email": to_email,
                    "template_key": template_key
                }))
                .bind(audit_hash)
                .fetch_optional(&self.pool)
                .await
                .map_err(|e| HandlerError::Transient(e.to_string()))?;
            }
            Err(err) => {
                let (next_status, backoff_seconds, permanent) =
                    next_email_retry_state(attempts, max_attempts);
                let next_attempts = attempts + 1;
                sqlx::query(
                    r#"
                    UPDATE email_outbox
                    SET status=$2,
                        next_attempt_at=CASE WHEN $2='retry_scheduled' THEN NOW() + ($3 * INTERVAL '1 second') ELSE next_attempt_at END,
                        last_error=$4,
                        updated_at=NOW()
                    WHERE id=$1
                    "#,
                )
                .bind(email_outbox_id)
                .bind(next_status)
                .bind(backoff_seconds)
                .bind(err.to_string())
                .execute(&self.pool)
                .await
                .map_err(|e| HandlerError::Transient(e.to_string()))?;
                let audit_hash = format!(
                    "{}:{}:{}",
                    email_outbox_id, "notification.email.failed", next_attempts
                );
                sqlx::query(
                    r#"
                    INSERT INTO audit_logs (
                        id, actor_user_id, actor_role, action, resource_type, resource_id,
                        request_id, correlation_id, payload, event_hash, created_at
                    ) VALUES (
                        $1, $2, 'system', 'notification.email.failed', 'email_outbox', $3,
                        NULL, $4, $5, $6, NOW()
                    )
                    ON CONFLICT (event_hash) DO NOTHING
                    RETURNING id
                    "#,
                )
                .bind(Uuid::now_v7())
                .bind(recipient_user_id)
                .bind(email_outbox_id)
                .bind(correlation_id)
                .bind(serde_json::json!({
                    "email_outbox_id": email_outbox_id,
                    "to_email": to_email,
                    "template_key": template_key,
                    "error": err.to_string(),
                    "attempts": next_attempts,
                    "max_attempts": max_attempts
                }))
                .bind(audit_hash)
                .fetch_optional(&self.pool)
                .await
                .map_err(|e| HandlerError::Transient(e.to_string()))?;
                if permanent {
                    sqlx::query(
                        r#"
                        INSERT INTO dead_letter_events (
                            id, original_event_id, original_subject, original_event_type, source, status,
                            payload, metadata, error_message, error_kind, created_at, updated_at
                        ) VALUES (
                            $1, NULL, 'email.poll', 'email.send.v1', 'manual', 'open',
                            $2, '{}'::jsonb, $3, 'max_attempts', NOW(), NOW()
                        )
                        "#,
                    )
                    .bind(Uuid::now_v7())
                    .bind(serde_json::json!({
                        "email_outbox_id": email_outbox_id,
                        "to_email": to_email,
                        "template_key": template_key
                    }))
                    .bind(err.to_string())
                    .execute(&self.pool)
                    .await
                    .map_err(|e| HandlerError::Transient(e.to_string()))?;
                }
            }
        }
        Ok(())
    }

    pub async fn process_due_once(&self, batch_size: i64) -> Result<usize, HandlerError> {
        let rows = sqlx::query(
            r#"
            SELECT id
            FROM email_outbox
            WHERE status IN ('pending', 'retry_scheduled')
              AND next_attempt_at <= NOW()
            ORDER BY next_attempt_at ASC, created_at ASC
            LIMIT $1
            "#,
        )
        .bind(batch_size)
        .fetch_all(&self.pool)
        .await
        .map_err(|e| HandlerError::Transient(e.to_string()))?;
        for row in &rows {
            let id: Uuid = row
                .try_get("id")
                .map_err(|e| HandlerError::Transient(e.to_string()))?;
            self.process_email_outbox_id(id, None).await?;
        }
        Ok(rows.len())
    }
}

pub struct EmailSendRequestedHandler {
    dispatcher: EmailOutboxDispatcher,
}

impl EmailSendRequestedHandler {
    pub fn new(dispatcher: EmailOutboxDispatcher) -> Self {
        Self { dispatcher }
    }
}

#[async_trait]
impl EventHandler for EmailSendRequestedHandler {
    fn name(&self) -> &'static str {
        "email-send-requested"
    }

    fn interested_subjects(&self) -> &'static [&'static str] {
        &["hermes.*.email.send.v1"]
    }

    async fn handle(
        &self,
        _ctx: HandlerContext,
        event: EventEnvelope,
    ) -> Result<HandlerResult, HandlerError> {
        let email_outbox_id = parse_email_outbox_id(&event.payload);
        let Some(email_outbox_id) = email_outbox_id else {
            return Err(HandlerError::InvalidPayload(
                "email_outbox_id is required".to_string(),
            ));
        };
        self.dispatcher
            .process_email_outbox_id(email_outbox_id, event.correlation_id.clone())
            .await?;
        Ok(HandlerResult::Succeeded(
            serde_json::json!({"email_outbox_id": email_outbox_id}),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn review_payload_deserialization_works() {
        let payload = serde_json::json!({
            "review_request_id": Uuid::now_v7(),
            "asset_id": Uuid::now_v7(),
            "asset_version_id": Uuid::now_v7(),
            "seller_id": Uuid::now_v7(),
            "reviewer_id": Uuid::now_v7(),
            "status": "approved",
            "decision_reason": "ok",
            "review_round": 1
        });
        let parsed: ReviewEventPayload = serde_json::from_value(payload).expect("deserialize");
        assert_eq!(parsed.status, "approved");
        assert_eq!(parsed.review_round, 1);
    }

    #[test]
    fn decision_template_maps_expected_statuses() {
        assert_eq!(
            decision_template("approved"),
            Some((
                "asset.review.approved",
                "asset_review_approved.seller.zh-CN"
            ))
        );
        assert_eq!(
            decision_template("rejected"),
            Some((
                "asset.review.rejected",
                "asset_review_rejected.seller.zh-CN"
            ))
        );
        assert_eq!(
            decision_template("changes_requested"),
            Some((
                "asset.review.changes_requested",
                "asset_review_changes_requested.seller.zh-CN"
            ))
        );
        assert_eq!(decision_template("pending_review"), None);
    }

    #[test]
    fn retry_state_marks_failed_after_max_attempts() {
        let (s1, b1, p1) = next_email_retry_state(0, 5);
        assert_eq!(s1, "retry_scheduled");
        assert_eq!(b1, 30);
        assert!(!p1);

        let (s2, b2, p2) = next_email_retry_state(4, 5);
        assert_eq!(s2, "failed");
        assert_eq!(b2, 480);
        assert!(p2);
    }

    #[test]
    fn idempotency_key_is_stable_and_distinguishes_recipients() {
        let rid = Uuid::now_v7();
        let u1 = Uuid::now_v7();
        let u2 = Uuid::now_v7();
        let a = review_email_idempotency_key(rid, "approved", "tpl", u1);
        let b = review_email_idempotency_key(rid, "approved", "tpl", u1);
        let c = review_email_idempotency_key(rid, "approved", "tpl", u2);
        assert_eq!(a, b);
        assert_ne!(a, c);
    }

    #[test]
    fn parse_email_outbox_id_validates_payload() {
        let id = Uuid::now_v7();
        let ok = serde_json::json!({ "email_outbox_id": id.to_string() });
        let missing = serde_json::json!({});
        let invalid = serde_json::json!({ "email_outbox_id": "not-a-uuid" });
        assert_eq!(parse_email_outbox_id(&ok), Some(id));
        assert_eq!(parse_email_outbox_id(&missing), None);
        assert_eq!(parse_email_outbox_id(&invalid), None);
    }

    #[test]
    fn recipient_preferences_gate_channels() {
        let recipient = Recipient {
            user_id: Uuid::now_v7(),
            role: "seller".to_string(),
            email: "seller@example.com".to_string(),
            display_name: None,
            in_app_enabled: false,
            email_enabled: true,
        };
        assert!(!should_create_in_app(&recipient));
        assert!(should_queue_review_email(&recipient));

        let recipient = Recipient {
            in_app_enabled: true,
            email_enabled: false,
            ..recipient
        };
        assert!(should_create_in_app(&recipient));
        assert!(!should_queue_review_email(&recipient));
    }
}
