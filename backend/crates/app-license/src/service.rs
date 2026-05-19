use std::time::Duration;

use base64ct::{Base64UrlUnpadded, Encoding};
use domain_license::{
    AccessGrantStatus, AccessGrantType, DeliveryMode, LicenseStatus, LicenseTokenType,
    compute_valid_until, ensure_access_grant_transition, ensure_license_transition,
    ensure_non_negative_limits,
};
use hmac::{Hmac, Mac};
use infra_config::LicenseConfig;
use infra_redis::RedisState;
use rand_core::{OsRng, RngCore};
use secrecy::{ExposeSecret, SecretString};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use sqlx::{PgPool, Postgres, Row, Transaction};
use subtle::ConstantTimeEq;
use time::OffsetDateTime;
use tracing::warn;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::{AppLicenseError, AppLicenseResult};

type HmacSha256 = Hmac<Sha256>;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OrderPaidEvent {
    pub source_event_id: Uuid,
    pub event_id: Uuid,
    pub order_id: Uuid,
    pub correlation_id: Option<String>,
    pub request_id: Option<String>,
    pub actor_user_id: Option<Uuid>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct LicenseSummary {
    pub id: Uuid,
    pub license_no: String,
    pub order_id: Uuid,
    pub order_item_id: Option<Uuid>,
    pub buyer_id: Uuid,
    pub seller_id: Uuid,
    pub listing_id: Uuid,
    pub sales_plan_id: Uuid,
    pub sales_plan_version_id: Uuid,
    pub asset_id: Uuid,
    pub asset_version_id: Uuid,
    pub status: String,
    pub license_scope: String,
    pub delivery_mode: String,
    pub valid_from: OffsetDateTime,
    pub valid_until: Option<OffsetDateTime>,
    pub max_downloads: Option<i32>,
    pub max_api_calls: Option<i64>,
    pub api_rate_limit_per_minute: Option<i32>,
    pub created_at: OffsetDateTime,
    pub updated_at: OffsetDateTime,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct AccessGrantSummary {
    pub id: Uuid,
    pub grant_no: String,
    pub license_id: Uuid,
    pub order_id: Uuid,
    pub order_item_id: Option<Uuid>,
    pub buyer_id: Uuid,
    pub seller_id: Uuid,
    pub asset_id: Uuid,
    pub asset_version_id: Uuid,
    pub grant_type: String,
    pub status: String,
    pub valid_from: OffsetDateTime,
    pub valid_until: Option<OffsetDateTime>,
    pub max_downloads: Option<i32>,
    pub used_downloads: i32,
    pub max_api_calls: Option<i64>,
    pub used_api_calls: i64,
    pub api_rate_limit_per_minute: Option<i32>,
    pub created_at: OffsetDateTime,
    pub updated_at: OffsetDateTime,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct LicenseEventSummary {
    pub id: Uuid,
    pub license_id: Option<Uuid>,
    pub access_grant_id: Option<Uuid>,
    pub license_token_id: Option<Uuid>,
    pub order_id: Option<Uuid>,
    pub order_item_id: Option<Uuid>,
    pub actor_id: Option<Uuid>,
    pub actor_role: Option<String>,
    pub event_type: String,
    pub from_status: Option<String>,
    pub to_status: Option<String>,
    pub comment: Option<String>,
    pub metadata: serde_json::Value,
    pub created_at: OffsetDateTime,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct LicenseTokenSummary {
    pub id: Uuid,
    pub license_id: Uuid,
    pub access_grant_id: Option<Uuid>,
    pub buyer_id: Uuid,
    pub token_type: String,
    pub status: String,
    pub token_prefix: String,
    pub token_hint: Option<String>,
    pub scopes: Vec<String>,
    pub expires_at: Option<OffsetDateTime>,
    pub last_used_at: Option<OffsetDateTime>,
    pub created_at: OffsetDateTime,
    pub updated_at: OffsetDateTime,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct CreateTokenResponse {
    pub license_token_id: Uuid,
    pub token_type: String,
    pub token: String,
    pub token_prefix: String,
    pub expires_at: Option<OffsetDateTime>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct AccessDecision {
    pub allowed: bool,
    pub license_id: Option<Uuid>,
    pub access_grant_id: Option<Uuid>,
    pub grant_type: Option<String>,
    pub reason: Option<String>,
    pub valid_until: Option<OffsetDateTime>,
    pub remaining_downloads: Option<i32>,
    pub remaining_api_calls: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct TokenIntrospectionResult {
    pub active: bool,
    pub scopes: Vec<String>,
    pub buyer_id: Option<Uuid>,
    pub asset_version_id: Option<Uuid>,
    pub license_id: Option<Uuid>,
    pub access_grant_id: Option<Uuid>,
    pub exp: Option<i64>,
}

#[derive(Clone)]
pub struct LicenseService {
    pub pool: PgPool,
    pub redis: Option<RedisState>,
    pub env: String,
    pub config: LicenseConfig,
}

impl LicenseService {
    pub fn new(
        pool: PgPool,
        redis: Option<RedisState>,
        env: impl Into<String>,
        config: LicenseConfig,
    ) -> Self {
        Self {
            pool,
            redis,
            env: env.into(),
            config,
        }
    }

    pub async fn issue_from_order_paid(&self, evt: OrderPaidEvent) -> AppLicenseResult<usize> {
        if !self.config.enabled || !self.config.issue_on_order_paid {
            return Ok(0);
        }

        let lock_key = self.issue_lock_key(evt.order_id);
        let mut lock_acquired = false;
        if let Some(redis) = &self.redis {
            match redis
                .set_nx_ex(
                    &lock_key,
                    &format!("{}", evt.event_id),
                    Duration::from_secs(120),
                )
                .await
            {
                Ok(v) => lock_acquired = v,
                Err(err) => warn!(error = %err, "failed to acquire license issue lock"),
            }
            if !lock_acquired {
                return Ok(0);
            }
        }

        let result = self.issue_from_order_paid_tx(evt).await;
        if lock_acquired {
            self.release_issue_lock(&lock_key).await;
        }
        result
    }

    async fn issue_from_order_paid_tx(&self, evt: OrderPaidEvent) -> AppLicenseResult<usize> {
        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(|_| AppLicenseError::Internal)?;

        let inbox_inserted = sqlx::query(
            r#"
            INSERT INTO inbox_events (
                id, source_event_id, event_id, handler_name, status,
                correlation_id, request_id, payload, created_at, updated_at
            ) VALUES (
                $1,$2,$3,'worker-license-issuer','processing',
                $4,$5,$6,NOW(),NOW()
            )
            ON CONFLICT (source_event_id, handler_name) DO NOTHING
            RETURNING id
            "#,
        )
        .bind(Uuid::now_v7())
        .bind(evt.source_event_id)
        .bind(evt.event_id)
        .bind(evt.correlation_id.as_deref())
        .bind(evt.request_id.as_deref())
        .bind(json!({"order_id": evt.order_id}))
        .fetch_optional(&mut *tx)
        .await
        .map_err(|_| AppLicenseError::Internal)?;

        if inbox_inserted.is_none() {
            tx.rollback().await.map_err(|_| AppLicenseError::Internal)?;
            return Ok(0);
        }

        let order_row = sqlx::query(
            r#"SELECT id, order_no, buyer_id, seller_id, listing_id, sales_plan_id, sales_plan_version_id,
                      asset_id, asset_version_id, status::text AS status, paid_at,
                      price_snapshot, license_terms_snapshot, delivery_terms_snapshot,
                      listing_snapshot, sales_plan_snapshot
               FROM orders WHERE id=$1 FOR UPDATE"#,
        )
        .bind(evt.order_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|_| AppLicenseError::Internal)?
        .ok_or(AppLicenseError::NotFound)?;

        let order_status: String = order_row
            .try_get("status")
            .map_err(|_| AppLicenseError::Internal)?;
        if order_status != "paid" {
            return Err(AppLicenseError::Unprocessable(
                "order status must be paid".to_string(),
            ));
        }

        let order_no: String = order_row
            .try_get("order_no")
            .map_err(|_| AppLicenseError::Internal)?;
        let buyer_id: Uuid = order_row
            .try_get("buyer_id")
            .map_err(|_| AppLicenseError::Internal)?;
        let seller_id: Uuid = order_row
            .try_get("seller_id")
            .map_err(|_| AppLicenseError::Internal)?;
        let listing_id: Uuid = order_row
            .try_get("listing_id")
            .map_err(|_| AppLicenseError::Internal)?;
        let sales_plan_id: Uuid = order_row
            .try_get("sales_plan_id")
            .map_err(|_| AppLicenseError::Internal)?;
        let sales_plan_version_id: Uuid = order_row
            .try_get("sales_plan_version_id")
            .map_err(|_| AppLicenseError::Internal)?;
        let asset_id: Uuid = order_row
            .try_get("asset_id")
            .map_err(|_| AppLicenseError::Internal)?;
        let asset_version_id: Uuid = order_row
            .try_get("asset_version_id")
            .map_err(|_| AppLicenseError::Internal)?;
        let paid_at: Option<OffsetDateTime> = order_row
            .try_get("paid_at")
            .map_err(|_| AppLicenseError::Internal)?;
        let paid_at = paid_at.unwrap_or_else(OffsetDateTime::now_utc);

        let price_snapshot: serde_json::Value = order_row
            .try_get("price_snapshot")
            .map_err(|_| AppLicenseError::Internal)?;
        let license_terms_snapshot: serde_json::Value = order_row
            .try_get("license_terms_snapshot")
            .map_err(|_| AppLicenseError::Internal)?;
        let delivery_terms_snapshot: serde_json::Value = order_row
            .try_get("delivery_terms_snapshot")
            .map_err(|_| AppLicenseError::Internal)?;
        let listing_snapshot: serde_json::Value = order_row
            .try_get("listing_snapshot")
            .map_err(|_| AppLicenseError::Internal)?;
        let sales_plan_snapshot: serde_json::Value = order_row
            .try_get("sales_plan_snapshot")
            .map_err(|_| AppLicenseError::Internal)?;

        let order_items = sqlx::query(
            r#"SELECT id, item_snapshot FROM order_items WHERE order_id=$1 ORDER BY created_at ASC"#,
        )
        .bind(evt.order_id)
        .fetch_all(&mut *tx)
        .await
        .map_err(|_| AppLicenseError::Internal)?;

        self.insert_outbox_in_tx(
            &mut tx,
            "license.issue_requested.v1",
            "order",
            Some(evt.order_id),
            evt.actor_user_id,
            evt.correlation_id.as_deref(),
            evt.request_id.as_deref().and_then(parse_uuid_opt),
            json!({
                "order_id": evt.order_id,
                "source_event_id": evt.source_event_id,
            }),
        )
        .await?;

        let mut created = 0usize;
        for item in order_items {
            let order_item_id: Uuid = item.try_get("id").map_err(|_| AppLicenseError::Internal)?;
            let item_snapshot: serde_json::Value = item
                .try_get("item_snapshot")
                .map_err(|_| AppLicenseError::Internal)?;

            let exists: Option<Uuid> =
                sqlx::query_scalar("SELECT id FROM licenses WHERE order_item_id=$1 LIMIT 1")
                    .bind(order_item_id)
                    .fetch_optional(&mut *tx)
                    .await
                    .map_err(|_| AppLicenseError::Internal)?;
            if exists.is_some() {
                continue;
            }

            let valid_days = license_terms_snapshot
                .get("valid_days")
                .and_then(|v| v.as_i64())
                .map(|v| v as i32);
            let max_downloads = license_terms_snapshot
                .get("download_limit")
                .and_then(|v| v.as_i64())
                .map(|v| v as i32);
            let max_api_calls = license_terms_snapshot
                .get("api_call_limit")
                .and_then(|v| v.as_i64());
            let api_rate_limit_per_minute = license_terms_snapshot
                .get("api_rate_limit_per_minute")
                .and_then(|v| v.as_i64())
                .map(|v| v as i32);
            ensure_non_negative_limits(max_downloads, max_api_calls)
                .map_err(|e| AppLicenseError::InvalidInput(e.to_string()))?;

            let valid_until = compute_valid_until(paid_at, valid_days);
            let license_scope = license_terms_snapshot
                .get("license_scope")
                .and_then(|v| v.as_str())
                .unwrap_or("download_once")
                .to_string();
            let delivery_mode_raw = delivery_terms_snapshot
                .get("delivery_mode")
                .and_then(|v| v.as_str())
                .unwrap_or("download")
                .to_string();
            let delivery_mode = parse_delivery_mode(&delivery_mode_raw)?;

            let license_id = Uuid::now_v7();
            let license_no = generate_license_no();
            let idempotency_key = format!("{}:{}", evt.order_id, order_item_id);
            let order_snapshot = json!({
                "order_id": evt.order_id,
                "order_no": order_no,
                "item_snapshot": item_snapshot,
                "listing_snapshot": listing_snapshot,
                "sales_plan_snapshot": sales_plan_snapshot,
            });

            sqlx::query(
                r#"INSERT INTO licenses (
                    id, license_no, order_id, order_item_id, buyer_id, seller_id,
                    listing_id, sales_plan_id, sales_plan_version_id, asset_id, asset_version_id,
                    status, license_scope, delivery_mode, valid_from, valid_until,
                    max_downloads, max_api_calls, api_rate_limit_per_minute,
                    terms, price_snapshot, license_terms_snapshot, delivery_terms_snapshot, order_snapshot,
                    source_event_id, idempotency_key, issued_at, created_at, updated_at
                ) VALUES (
                    $1,$2,$3,$4,$5,$6,
                    $7,$8,$9,$10,$11,
                    'active',$12,$13,$14,$15,
                    $16,$17,$18,
                    $19,$20,$21,$22,$23,
                    $24,$25,NOW(),NOW(),NOW()
                )"#,
            )
            .bind(license_id)
            .bind(&license_no)
            .bind(evt.order_id)
            .bind(order_item_id)
            .bind(buyer_id)
            .bind(seller_id)
            .bind(listing_id)
            .bind(sales_plan_id)
            .bind(sales_plan_version_id)
            .bind(asset_id)
            .bind(asset_version_id)
            .bind(&license_scope)
            .bind(&delivery_mode_raw)
            .bind(paid_at)
            .bind(valid_until)
            .bind(max_downloads)
            .bind(max_api_calls)
            .bind(api_rate_limit_per_minute)
            .bind(license_terms_snapshot.clone())
            .bind(price_snapshot.clone())
            .bind(license_terms_snapshot.clone())
            .bind(delivery_terms_snapshot.clone())
            .bind(order_snapshot.clone())
            .bind(evt.source_event_id)
            .bind(&idempotency_key)
            .execute(&mut *tx)
            .await
            .map_err(map_sqlx_error)?;

            self.insert_license_event_in_tx(
                &mut tx,
                Some(license_id),
                None,
                None,
                Some(evt.order_id),
                Some(order_item_id),
                evt.actor_user_id,
                Some("worker"),
                "license_issued",
                Some("pending_issue"),
                Some("active"),
                None,
                json!({"license_no": license_no}),
                Some(evt.source_event_id),
                evt.request_id.as_deref(),
                evt.correlation_id.as_deref(),
            )
            .await?;

            self.insert_audit_log_in_tx(
                &mut tx,
                evt.actor_user_id,
                Some("worker"),
                "license.issued",
                "license",
                Some(license_id),
                evt.request_id.as_deref(),
                evt.correlation_id.as_deref(),
                json!({
                    "license_id": license_id,
                    "license_no": license_no,
                    "order_id": evt.order_id,
                    "order_item_id": order_item_id,
                    "buyer_id": buyer_id,
                    "seller_id": seller_id,
                    "listing_id": listing_id,
                    "sales_plan_id": sales_plan_id,
                    "sales_plan_version_id": sales_plan_version_id,
                    "asset_id": asset_id,
                    "asset_version_id": asset_version_id,
                    "from_status": "pending_issue",
                    "to_status": "active",
                    "reason": serde_json::Value::Null,
                    "request_id": evt.request_id,
                    "correlation_id": evt.correlation_id,
                }),
                hash_event("license.issued", &[license_id.to_string()]),
            )
            .await?;

            self.insert_outbox_in_tx(
                &mut tx,
                "license.issued.v1",
                "license",
                Some(license_id),
                evt.actor_user_id,
                evt.correlation_id.as_deref(),
                evt.request_id.as_deref().and_then(parse_uuid_opt),
                json!({
                    "license_id": license_id,
                    "license_no": license_no,
                    "order_id": evt.order_id,
                    "order_item_id": order_item_id,
                    "buyer_id": buyer_id,
                    "seller_id": seller_id,
                    "listing_id": listing_id,
                    "sales_plan_id": sales_plan_id,
                    "sales_plan_version_id": sales_plan_version_id,
                    "asset_id": asset_id,
                    "asset_version_id": asset_version_id,
                    "license_scope": license_scope,
                    "delivery_mode": delivery_mode_raw,
                    "valid_from": paid_at,
                    "valid_until": valid_until,
                    "max_downloads": max_downloads,
                    "max_api_calls": max_api_calls,
                }),
            )
            .await?;

            for grant_type in delivery_mode.grants() {
                let grant_id = Uuid::now_v7();
                let grant_no = generate_grant_no();
                let (grant_max_downloads, grant_max_api_calls) = match grant_type {
                    AccessGrantType::Download => (max_downloads, None),
                    AccessGrantType::Api => (None, max_api_calls),
                };
                sqlx::query(
                    r#"INSERT INTO access_grants (
                        id, grant_no, license_id, order_id, order_item_id, buyer_id, seller_id,
                        asset_id, asset_version_id, grant_type, status,
                        valid_from, valid_until, max_downloads, used_downloads,
                        max_api_calls, used_api_calls, api_rate_limit_per_minute,
                        policy, issued_at, created_at, updated_at
                    ) VALUES (
                        $1,$2,$3,$4,$5,$6,$7,
                        $8,$9,$10::access_grant_type,'active',
                        $11,$12,$13,0,
                        $14,0,$15,
                        $16,NOW(),NOW(),NOW()
                    )"#,
                )
                .bind(grant_id)
                .bind(&grant_no)
                .bind(license_id)
                .bind(evt.order_id)
                .bind(order_item_id)
                .bind(buyer_id)
                .bind(seller_id)
                .bind(asset_id)
                .bind(asset_version_id)
                .bind(grant_type.as_str())
                .bind(paid_at)
                .bind(valid_until)
                .bind(grant_max_downloads)
                .bind(grant_max_api_calls)
                .bind(api_rate_limit_per_minute)
                .bind(delivery_terms_snapshot.clone())
                .execute(&mut *tx)
                .await
                .map_err(map_sqlx_error)?;

                self.insert_license_event_in_tx(
                    &mut tx,
                    Some(license_id),
                    Some(grant_id),
                    None,
                    Some(evt.order_id),
                    Some(order_item_id),
                    evt.actor_user_id,
                    Some("worker"),
                    "access_grant_created",
                    None,
                    Some("active"),
                    None,
                    json!({"grant_no": grant_no, "grant_type": grant_type.as_str()}),
                    Some(evt.source_event_id),
                    evt.request_id.as_deref(),
                    evt.correlation_id.as_deref(),
                )
                .await?;

                self.insert_audit_log_in_tx(
                    &mut tx,
                    evt.actor_user_id,
                    Some("worker"),
                    "access_grant.created",
                    "access_grant",
                    Some(grant_id),
                    evt.request_id.as_deref(),
                    evt.correlation_id.as_deref(),
                    json!({
                        "license_id": license_id,
                        "access_grant_id": grant_id,
                        "order_id": evt.order_id,
                        "order_item_id": order_item_id,
                        "buyer_id": buyer_id,
                        "seller_id": seller_id,
                        "listing_id": listing_id,
                        "sales_plan_id": sales_plan_id,
                        "sales_plan_version_id": sales_plan_version_id,
                        "asset_id": asset_id,
                        "asset_version_id": asset_version_id,
                        "from_status": serde_json::Value::Null,
                        "to_status": "active",
                        "reason": serde_json::Value::Null,
                        "request_id": evt.request_id,
                        "correlation_id": evt.correlation_id,
                    }),
                    hash_event("access_grant.created", &[grant_id.to_string()]),
                )
                .await?;

                self.insert_outbox_in_tx(
                    &mut tx,
                    "access_grant.created.v1",
                    "access_grant",
                    Some(grant_id),
                    evt.actor_user_id,
                    evt.correlation_id.as_deref(),
                    evt.request_id.as_deref().and_then(parse_uuid_opt),
                    json!({
                        "access_grant_id": grant_id,
                        "grant_no": grant_no,
                        "license_id": license_id,
                        "buyer_id": buyer_id,
                        "seller_id": seller_id,
                        "asset_id": asset_id,
                        "asset_version_id": asset_version_id,
                        "grant_type": grant_type.as_str(),
                        "valid_from": paid_at,
                        "valid_until": valid_until,
                        "max_downloads": grant_max_downloads,
                        "max_api_calls": grant_max_api_calls,
                    }),
                )
                .await?;
            }

            created += 1;
        }

        sqlx::query(
            "UPDATE inbox_events SET status='processed', processed_at=NOW(), updated_at=NOW() WHERE source_event_id=$1 AND handler_name='worker-license-issuer'",
        )
        .bind(evt.source_event_id)
        .execute(&mut *tx)
        .await
        .map_err(|_| AppLicenseError::Internal)?;

        tx.commit().await.map_err(|_| AppLicenseError::Internal)?;

        if created > 0 {
            self.invalidate_buyer_license_lists(buyer_id).await;
        }

        Ok(created)
    }

    pub async fn list_licenses_for_buyer(
        &self,
        buyer_id: Uuid,
        status: Option<String>,
        page: i64,
        page_size: i64,
    ) -> AppLicenseResult<Vec<LicenseSummary>> {
        let page = page.max(1);
        let page_size = page_size.clamp(1, 100);
        let offset = (page - 1) * page_size;

        let cache_key = self.buyer_list_cache_key(buyer_id, status.as_deref(), page, page_size);
        if let Some(redis) = &self.redis
            && let Ok(Some(raw)) = redis.get_string(&cache_key).await
            && let Ok(parsed) = serde_json::from_str::<Vec<LicenseSummary>>(&raw)
        {
            return Ok(parsed);
        }

        let rows = if let Some(status) = status {
            sqlx::query(
                r#"SELECT id, license_no, order_id, order_item_id, buyer_id, seller_id, listing_id,
                          sales_plan_id, sales_plan_version_id, asset_id, asset_version_id,
                          status::text AS status, license_scope, delivery_mode, valid_from, valid_until,
                          max_downloads, max_api_calls, api_rate_limit_per_minute,
                          created_at, updated_at
                   FROM licenses
                   WHERE buyer_id=$1 AND status=$2::license_status
                   ORDER BY created_at DESC LIMIT $3 OFFSET $4"#,
            )
            .bind(buyer_id)
            .bind(status)
            .bind(page_size)
            .bind(offset)
            .fetch_all(&self.pool)
            .await
            .map_err(|_| AppLicenseError::Internal)?
        } else {
            sqlx::query(
                r#"SELECT id, license_no, order_id, order_item_id, buyer_id, seller_id, listing_id,
                          sales_plan_id, sales_plan_version_id, asset_id, asset_version_id,
                          status::text AS status, license_scope, delivery_mode, valid_from, valid_until,
                          max_downloads, max_api_calls, api_rate_limit_per_minute,
                          created_at, updated_at
                   FROM licenses
                   WHERE buyer_id=$1
                   ORDER BY created_at DESC LIMIT $2 OFFSET $3"#,
            )
            .bind(buyer_id)
            .bind(page_size)
            .bind(offset)
            .fetch_all(&self.pool)
            .await
            .map_err(|_| AppLicenseError::Internal)?
        };

        let mut result = Vec::with_capacity(rows.len());
        for row in rows {
            result.push(row_to_license_summary(&row)?);
        }

        if let Some(redis) = &self.redis
            && let Ok(raw) = serde_json::to_string(&result)
        {
            let _ = redis
                .set_string_ex(&cache_key, &raw, Duration::from_secs(60))
                .await;
        }

        Ok(result)
    }

    pub async fn get_license_for_buyer(
        &self,
        buyer_id: Uuid,
        license_id: Uuid,
    ) -> AppLicenseResult<LicenseSummary> {
        let cache_key = self.summary_cache_key(license_id);
        if let Some(redis) = &self.redis
            && let Ok(Some(raw)) = redis.get_string(&cache_key).await
            && let Ok(parsed) = serde_json::from_str::<LicenseSummary>(&raw)
            && parsed.buyer_id == buyer_id
        {
            return Ok(parsed);
        }

        let row = sqlx::query(
            r#"SELECT id, license_no, order_id, order_item_id, buyer_id, seller_id, listing_id,
                      sales_plan_id, sales_plan_version_id, asset_id, asset_version_id,
                      status::text AS status, license_scope, delivery_mode, valid_from, valid_until,
                      max_downloads, max_api_calls, api_rate_limit_per_minute,
                      created_at, updated_at
               FROM licenses WHERE id=$1 AND buyer_id=$2 LIMIT 1"#,
        )
        .bind(license_id)
        .bind(buyer_id)
        .fetch_optional(&self.pool)
        .await
        .map_err(|_| AppLicenseError::Internal)?
        .ok_or(AppLicenseError::NotFound)?;

        let summary = row_to_license_summary(&row)?;
        if let Some(redis) = &self.redis
            && let Ok(raw) = serde_json::to_string(&summary)
        {
            let _ = redis
                .set_string_ex(&cache_key, &raw, Duration::from_secs(300))
                .await;
        }
        Ok(summary)
    }

    pub async fn list_access_grants_for_buyer(
        &self,
        buyer_id: Uuid,
        license_id: Uuid,
    ) -> AppLicenseResult<Vec<AccessGrantSummary>> {
        let rows = sqlx::query(
            r#"SELECT id, grant_no, license_id, order_id, order_item_id, buyer_id, seller_id, asset_id,
                      asset_version_id, grant_type::text AS grant_type, status::text AS status,
                      valid_from, valid_until, max_downloads, used_downloads,
                      max_api_calls, used_api_calls, api_rate_limit_per_minute,
                      created_at, updated_at
               FROM access_grants
               WHERE license_id=$1 AND buyer_id=$2
               ORDER BY created_at ASC"#,
        )
        .bind(license_id)
        .bind(buyer_id)
        .fetch_all(&self.pool)
        .await
        .map_err(|_| AppLicenseError::Internal)?;

        let mut result = Vec::with_capacity(rows.len());
        for row in rows {
            result.push(row_to_grant_summary(&row)?);
        }
        Ok(result)
    }

    pub async fn list_licenses_for_seller(
        &self,
        seller_id: Uuid,
        status: Option<String>,
        page: i64,
        page_size: i64,
    ) -> AppLicenseResult<Vec<LicenseSummary>> {
        let page = page.max(1);
        let page_size = page_size.clamp(1, 100);
        let offset = (page - 1) * page_size;
        let rows = if let Some(status) = status {
            sqlx::query(
                r#"SELECT id, license_no, order_id, order_item_id, buyer_id, seller_id, listing_id,
                          sales_plan_id, sales_plan_version_id, asset_id, asset_version_id,
                          status::text AS status, license_scope, delivery_mode, valid_from, valid_until,
                          max_downloads, max_api_calls, api_rate_limit_per_minute,
                          created_at, updated_at
                   FROM licenses
                   WHERE seller_id=$1 AND status=$2::license_status
                   ORDER BY created_at DESC LIMIT $3 OFFSET $4"#,
            )
            .bind(seller_id)
            .bind(status)
            .bind(page_size)
            .bind(offset)
            .fetch_all(&self.pool)
            .await
            .map_err(|_| AppLicenseError::Internal)?
        } else {
            sqlx::query(
                r#"SELECT id, license_no, order_id, order_item_id, buyer_id, seller_id, listing_id,
                          sales_plan_id, sales_plan_version_id, asset_id, asset_version_id,
                          status::text AS status, license_scope, delivery_mode, valid_from, valid_until,
                          max_downloads, max_api_calls, api_rate_limit_per_minute,
                          created_at, updated_at
                   FROM licenses
                   WHERE seller_id=$1
                   ORDER BY created_at DESC LIMIT $2 OFFSET $3"#,
            )
            .bind(seller_id)
            .bind(page_size)
            .bind(offset)
            .fetch_all(&self.pool)
            .await
            .map_err(|_| AppLicenseError::Internal)?
        };

        let mut result = Vec::with_capacity(rows.len());
        for row in rows {
            result.push(row_to_license_summary(&row)?);
        }
        Ok(result)
    }

    pub async fn get_license_for_seller(
        &self,
        seller_id: Uuid,
        license_id: Uuid,
    ) -> AppLicenseResult<LicenseSummary> {
        let row = sqlx::query(
            r#"SELECT id, license_no, order_id, order_item_id, buyer_id, seller_id, listing_id,
                      sales_plan_id, sales_plan_version_id, asset_id, asset_version_id,
                      status::text AS status, license_scope, delivery_mode, valid_from, valid_until,
                      max_downloads, max_api_calls, api_rate_limit_per_minute,
                      created_at, updated_at
               FROM licenses WHERE id=$1 AND seller_id=$2 LIMIT 1"#,
        )
        .bind(license_id)
        .bind(seller_id)
        .fetch_optional(&self.pool)
        .await
        .map_err(|_| AppLicenseError::Internal)?
        .ok_or(AppLicenseError::NotFound)?;
        row_to_license_summary(&row)
    }

    pub async fn list_licenses_admin(
        &self,
        status: Option<String>,
        page: i64,
        page_size: i64,
    ) -> AppLicenseResult<Vec<LicenseSummary>> {
        let page = page.max(1);
        let page_size = page_size.clamp(1, 100);
        let offset = (page - 1) * page_size;
        let rows = if let Some(status) = status {
            sqlx::query(
                r#"SELECT id, license_no, order_id, order_item_id, buyer_id, seller_id, listing_id,
                          sales_plan_id, sales_plan_version_id, asset_id, asset_version_id,
                          status::text AS status, license_scope, delivery_mode, valid_from, valid_until,
                          max_downloads, max_api_calls, api_rate_limit_per_minute,
                          created_at, updated_at
                   FROM licenses
                   WHERE status=$1::license_status
                   ORDER BY created_at DESC LIMIT $2 OFFSET $3"#,
            )
            .bind(status)
            .bind(page_size)
            .bind(offset)
            .fetch_all(&self.pool)
            .await
            .map_err(|_| AppLicenseError::Internal)?
        } else {
            sqlx::query(
                r#"SELECT id, license_no, order_id, order_item_id, buyer_id, seller_id, listing_id,
                          sales_plan_id, sales_plan_version_id, asset_id, asset_version_id,
                          status::text AS status, license_scope, delivery_mode, valid_from, valid_until,
                          max_downloads, max_api_calls, api_rate_limit_per_minute,
                          created_at, updated_at
                   FROM licenses
                   ORDER BY created_at DESC LIMIT $1 OFFSET $2"#,
            )
            .bind(page_size)
            .bind(offset)
            .fetch_all(&self.pool)
            .await
            .map_err(|_| AppLicenseError::Internal)?
        };

        let mut result = Vec::with_capacity(rows.len());
        for row in rows {
            result.push(row_to_license_summary(&row)?);
        }
        Ok(result)
    }

    pub async fn get_license_admin(&self, license_id: Uuid) -> AppLicenseResult<LicenseSummary> {
        let row = sqlx::query(
            r#"SELECT id, license_no, order_id, order_item_id, buyer_id, seller_id, listing_id,
                      sales_plan_id, sales_plan_version_id, asset_id, asset_version_id,
                      status::text AS status, license_scope, delivery_mode, valid_from, valid_until,
                      max_downloads, max_api_calls, api_rate_limit_per_minute,
                      created_at, updated_at
               FROM licenses WHERE id=$1 LIMIT 1"#,
        )
        .bind(license_id)
        .fetch_optional(&self.pool)
        .await
        .map_err(|_| AppLicenseError::Internal)?
        .ok_or(AppLicenseError::NotFound)?;
        row_to_license_summary(&row)
    }

    pub async fn list_license_events_admin(
        &self,
        license_id: Uuid,
    ) -> AppLicenseResult<Vec<LicenseEventSummary>> {
        let rows = sqlx::query(
            r#"SELECT id, license_id, access_grant_id, license_token_id, order_id, order_item_id,
                      actor_id, actor_role, event_type::text AS event_type, from_status, to_status,
                      comment, metadata, created_at
               FROM license_events WHERE license_id=$1 ORDER BY created_at DESC"#,
        )
        .bind(license_id)
        .fetch_all(&self.pool)
        .await
        .map_err(|_| AppLicenseError::Internal)?;
        let mut result = Vec::with_capacity(rows.len());
        for row in rows {
            result.push(row_to_license_event_summary(&row)?);
        }
        Ok(result)
    }

    pub async fn list_access_grants_admin(
        &self,
        status: Option<String>,
        page: i64,
        page_size: i64,
    ) -> AppLicenseResult<Vec<AccessGrantSummary>> {
        let page = page.max(1);
        let page_size = page_size.clamp(1, 100);
        let offset = (page - 1) * page_size;

        let rows = if let Some(status) = status {
            sqlx::query(
                r#"SELECT id, grant_no, license_id, order_id, order_item_id, buyer_id, seller_id, asset_id,
                      asset_version_id, grant_type::text AS grant_type, status::text AS status,
                      valid_from, valid_until, max_downloads, used_downloads,
                      max_api_calls, used_api_calls, api_rate_limit_per_minute,
                      created_at, updated_at
               FROM access_grants
               WHERE status=$1::access_grant_status
               ORDER BY created_at DESC LIMIT $2 OFFSET $3"#,
            )
            .bind(status)
            .bind(page_size)
            .bind(offset)
            .fetch_all(&self.pool)
            .await
            .map_err(|_| AppLicenseError::Internal)?
        } else {
            sqlx::query(
                r#"SELECT id, grant_no, license_id, order_id, order_item_id, buyer_id, seller_id, asset_id,
                      asset_version_id, grant_type::text AS grant_type, status::text AS status,
                      valid_from, valid_until, max_downloads, used_downloads,
                      max_api_calls, used_api_calls, api_rate_limit_per_minute,
                      created_at, updated_at
               FROM access_grants
               ORDER BY created_at DESC LIMIT $1 OFFSET $2"#,
            )
            .bind(page_size)
            .bind(offset)
            .fetch_all(&self.pool)
            .await
            .map_err(|_| AppLicenseError::Internal)?
        };

        let mut result = Vec::with_capacity(rows.len());
        for row in rows {
            result.push(row_to_grant_summary(&row)?);
        }
        Ok(result)
    }

    pub async fn get_access_grant_admin(
        &self,
        grant_id: Uuid,
    ) -> AppLicenseResult<AccessGrantSummary> {
        let row = sqlx::query(
            r#"SELECT id, grant_no, license_id, order_id, order_item_id, buyer_id, seller_id, asset_id,
                      asset_version_id, grant_type::text AS grant_type, status::text AS status,
                      valid_from, valid_until, max_downloads, used_downloads,
                      max_api_calls, used_api_calls, api_rate_limit_per_minute,
                      created_at, updated_at
               FROM access_grants WHERE id=$1 LIMIT 1"#,
        )
        .bind(grant_id)
        .fetch_optional(&self.pool)
        .await
        .map_err(|_| AppLicenseError::Internal)?
        .ok_or(AppLicenseError::NotFound)?;
        row_to_grant_summary(&row)
    }

    pub async fn suspend_license(
        &self,
        admin_id: Uuid,
        license_id: Uuid,
        reason: Option<String>,
        request_id: Option<String>,
        correlation_id: Option<String>,
    ) -> AppLicenseResult<LicenseSummary> {
        self.transition_license_status(
            admin_id,
            license_id,
            "active",
            "suspended",
            "license.suspended",
            "license_suspended",
            reason,
            request_id,
            correlation_id,
            true,
        )
        .await
    }

    pub async fn resume_license(
        &self,
        admin_id: Uuid,
        license_id: Uuid,
        reason: Option<String>,
        request_id: Option<String>,
        correlation_id: Option<String>,
    ) -> AppLicenseResult<LicenseSummary> {
        self.transition_license_status(
            admin_id,
            license_id,
            "suspended",
            "active",
            "license.resumed",
            "license_resumed",
            reason,
            request_id,
            correlation_id,
            false,
        )
        .await
    }

    pub async fn revoke_license(
        &self,
        admin_id: Uuid,
        license_id: Uuid,
        reason: Option<String>,
        request_id: Option<String>,
        correlation_id: Option<String>,
    ) -> AppLicenseResult<LicenseSummary> {
        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(|_| AppLicenseError::Internal)?;
        let row = sqlx::query(
            "SELECT id, status::text AS status, buyer_id FROM licenses WHERE id=$1 FOR UPDATE",
        )
        .bind(license_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|_| AppLicenseError::Internal)?
        .ok_or(AppLicenseError::NotFound)?;
        let from_status: String = row
            .try_get("status")
            .map_err(|_| AppLicenseError::Internal)?;
        let buyer_id: Uuid = row
            .try_get("buyer_id")
            .map_err(|_| AppLicenseError::Internal)?;

        if from_status != "active" && from_status != "suspended" {
            return Err(AppLicenseError::Unprocessable(
                "license status must be active or suspended".to_string(),
            ));
        }

        ensure_license_transition(parse_license_status(&from_status)?, LicenseStatus::Revoked)
            .map_err(|e| AppLicenseError::Unprocessable(e.to_string()))?;

        sqlx::query(
            "UPDATE licenses SET status='revoked', revoked_at=NOW(), revoked_by=$2, revoke_reason=$3, updated_at=NOW() WHERE id=$1",
        )
        .bind(license_id)
        .bind(admin_id)
        .bind(reason.as_deref())
        .execute(&mut *tx)
        .await
        .map_err(|_| AppLicenseError::Internal)?;

        sqlx::query(
            "UPDATE access_grants SET status='revoked', revoked_at=NOW(), revoked_by=$2, revoke_reason=$3, updated_at=NOW() WHERE license_id=$1 AND status IN ('active','suspended')",
        )
        .bind(license_id)
        .bind(admin_id)
        .bind(reason.as_deref())
        .execute(&mut *tx)
        .await
        .map_err(|_| AppLicenseError::Internal)?;

        sqlx::query(
            "UPDATE license_tokens SET status='revoked', revoked_at=NOW(), revoked_by=$2, revoke_reason=$3, updated_at=NOW() WHERE license_id=$1 AND status IN ('active','rotated')",
        )
        .bind(license_id)
        .bind(admin_id)
        .bind(reason.as_deref())
        .execute(&mut *tx)
        .await
        .map_err(|_| AppLicenseError::Internal)?;

        self.insert_license_event_in_tx(
            &mut tx,
            Some(license_id),
            None,
            None,
            None,
            None,
            Some(admin_id),
            Some("admin"),
            "license_revoked",
            Some(&from_status),
            Some("revoked"),
            reason.as_deref(),
            json!({}),
            None,
            request_id.as_deref(),
            correlation_id.as_deref(),
        )
        .await?;

        self.insert_audit_log_in_tx(
            &mut tx,
            Some(admin_id),
            Some("admin"),
            "license.revoked",
            "license",
            Some(license_id),
            request_id.as_deref(),
            correlation_id.as_deref(),
            json!({
                "license_id": license_id,
                "from_status": from_status,
                "to_status": "revoked",
                "reason": reason,
            }),
            hash_event("license.revoked", &[license_id.to_string()]),
        )
        .await?;

        self.insert_outbox_in_tx(
            &mut tx,
            "license.revoked.v1",
            "license",
            Some(license_id),
            Some(admin_id),
            correlation_id.as_deref(),
            request_id.as_deref().and_then(parse_uuid_opt),
            json!({"license_id": license_id, "reason": reason}),
        )
        .await?;

        self.insert_outbox_in_tx(
            &mut tx,
            "access_grant.revoked.v1",
            "license",
            Some(license_id),
            Some(admin_id),
            correlation_id.as_deref(),
            request_id.as_deref().and_then(parse_uuid_opt),
            json!({"license_id": license_id, "reason": reason}),
        )
        .await?;

        sqlx::query("UPDATE licenses SET version = version + 1 WHERE id=$1")
            .bind(license_id)
            .execute(&mut *tx)
            .await
            .map_err(|_| AppLicenseError::Internal)?;

        tx.commit().await.map_err(|_| AppLicenseError::Internal)?;
        self.bump_revocation_version_cache(license_id).await;
        self.invalidate_for_license(license_id, buyer_id).await;
        self.get_license_admin(license_id).await
    }

    pub async fn suspend_access_grant(
        &self,
        admin_id: Uuid,
        grant_id: Uuid,
        reason: Option<String>,
        request_id: Option<String>,
        correlation_id: Option<String>,
    ) -> AppLicenseResult<AccessGrantSummary> {
        self.transition_grant_status(
            admin_id,
            grant_id,
            "active",
            "suspended",
            "access_grant.suspended",
            "access_grant_suspended",
            reason,
            request_id,
            correlation_id,
        )
        .await
    }

    pub async fn resume_access_grant(
        &self,
        admin_id: Uuid,
        grant_id: Uuid,
        reason: Option<String>,
        request_id: Option<String>,
        correlation_id: Option<String>,
    ) -> AppLicenseResult<AccessGrantSummary> {
        self.transition_grant_status(
            admin_id,
            grant_id,
            "suspended",
            "active",
            "access_grant.resumed",
            "access_grant_resumed",
            reason,
            request_id,
            correlation_id,
        )
        .await
    }

    pub async fn revoke_access_grant(
        &self,
        admin_id: Uuid,
        grant_id: Uuid,
        reason: Option<String>,
        request_id: Option<String>,
        correlation_id: Option<String>,
    ) -> AppLicenseResult<AccessGrantSummary> {
        self.transition_grant_status(
            admin_id,
            grant_id,
            "active_or_suspended",
            "revoked",
            "access_grant.revoked",
            "access_grant_revoked",
            reason,
            request_id,
            correlation_id,
        )
        .await
    }

    pub async fn check_access_grant(
        &self,
        buyer_id: Uuid,
        asset_version_id: Uuid,
        grant_type: AccessGrantType,
    ) -> AppLicenseResult<AccessDecision> {
        let key = self.grant_check_cache_key(buyer_id, asset_version_id, grant_type.as_str());
        if let Some(redis) = &self.redis
            && let Ok(Some(cached)) = redis.get_json::<AccessDecision>(&key).await
        {
            return Ok(cached);
        }

        let row = sqlx::query(
            r#"
            SELECT l.id AS license_id,
                   l.status::text AS license_status,
                   l.valid_from AS license_valid_from,
                   l.valid_until AS license_valid_until,
                   g.id AS grant_id,
                   g.status::text AS grant_status,
                   g.valid_from AS grant_valid_from,
                   g.valid_until AS grant_valid_until,
                   g.max_downloads,
                   g.used_downloads,
                   g.max_api_calls,
                   g.used_api_calls
            FROM access_grants g
            JOIN licenses l ON l.id = g.license_id
            WHERE g.buyer_id=$1
              AND g.asset_version_id=$2
              AND g.grant_type=$3::access_grant_type
            ORDER BY g.created_at DESC
            LIMIT 1
            "#,
        )
        .bind(buyer_id)
        .bind(asset_version_id)
        .bind(grant_type.as_str())
        .fetch_optional(&self.pool)
        .await
        .map_err(|_| AppLicenseError::Internal)?;

        let now = OffsetDateTime::now_utc();
        let decision = if let Some(row) = row {
            let license_status: String = row
                .try_get("license_status")
                .map_err(|_| AppLicenseError::Internal)?;
            let grant_status: String = row
                .try_get("grant_status")
                .map_err(|_| AppLicenseError::Internal)?;
            let license_valid_from: OffsetDateTime = row
                .try_get("license_valid_from")
                .map_err(|_| AppLicenseError::Internal)?;
            let license_valid_until: Option<OffsetDateTime> = row
                .try_get("license_valid_until")
                .map_err(|_| AppLicenseError::Internal)?;
            let grant_valid_from: OffsetDateTime = row
                .try_get("grant_valid_from")
                .map_err(|_| AppLicenseError::Internal)?;
            let grant_valid_until: Option<OffsetDateTime> = row
                .try_get("grant_valid_until")
                .map_err(|_| AppLicenseError::Internal)?;
            let max_downloads: Option<i32> = row
                .try_get("max_downloads")
                .map_err(|_| AppLicenseError::Internal)?;
            let used_downloads: i32 = row
                .try_get("used_downloads")
                .map_err(|_| AppLicenseError::Internal)?;
            let max_api_calls: Option<i64> = row
                .try_get("max_api_calls")
                .map_err(|_| AppLicenseError::Internal)?;
            let used_api_calls: i64 = row
                .try_get("used_api_calls")
                .map_err(|_| AppLicenseError::Internal)?;
            let license_id: Uuid = row
                .try_get("license_id")
                .map_err(|_| AppLicenseError::Internal)?;
            let grant_id: Uuid = row
                .try_get("grant_id")
                .map_err(|_| AppLicenseError::Internal)?;

            if license_status != "active" {
                AccessDecision {
                    allowed: false,
                    license_id: Some(license_id),
                    access_grant_id: Some(grant_id),
                    grant_type: Some(grant_type.as_str().to_string()),
                    reason: Some("license_not_active".to_string()),
                    valid_until: license_valid_until,
                    remaining_downloads: None,
                    remaining_api_calls: None,
                }
            } else if grant_status != "active" {
                AccessDecision {
                    allowed: false,
                    license_id: Some(license_id),
                    access_grant_id: Some(grant_id),
                    grant_type: Some(grant_type.as_str().to_string()),
                    reason: Some("access_grant_not_active".to_string()),
                    valid_until: grant_valid_until,
                    remaining_downloads: None,
                    remaining_api_calls: None,
                }
            } else if now < license_valid_from || now < grant_valid_from {
                AccessDecision {
                    allowed: false,
                    license_id: Some(license_id),
                    access_grant_id: Some(grant_id),
                    grant_type: Some(grant_type.as_str().to_string()),
                    reason: Some("not_started".to_string()),
                    valid_until: grant_valid_until,
                    remaining_downloads: None,
                    remaining_api_calls: None,
                }
            } else if license_valid_until.is_some_and(|v| now >= v)
                || grant_valid_until.is_some_and(|v| now >= v)
            {
                AccessDecision {
                    allowed: false,
                    license_id: Some(license_id),
                    access_grant_id: Some(grant_id),
                    grant_type: Some(grant_type.as_str().to_string()),
                    reason: Some("license_expired".to_string()),
                    valid_until: grant_valid_until.or(license_valid_until),
                    remaining_downloads: None,
                    remaining_api_calls: None,
                }
            } else {
                match grant_type {
                    AccessGrantType::Download => {
                        if let Some(limit) = max_downloads {
                            let remaining = limit.saturating_sub(used_downloads);
                            if remaining <= 0 {
                                AccessDecision {
                                    allowed: false,
                                    license_id: Some(license_id),
                                    access_grant_id: Some(grant_id),
                                    grant_type: Some(grant_type.as_str().to_string()),
                                    reason: Some("download_limit_exceeded".to_string()),
                                    valid_until: grant_valid_until.or(license_valid_until),
                                    remaining_downloads: Some(0),
                                    remaining_api_calls: None,
                                }
                            } else {
                                AccessDecision {
                                    allowed: true,
                                    license_id: Some(license_id),
                                    access_grant_id: Some(grant_id),
                                    grant_type: Some(grant_type.as_str().to_string()),
                                    reason: None,
                                    valid_until: grant_valid_until.or(license_valid_until),
                                    remaining_downloads: Some(remaining),
                                    remaining_api_calls: None,
                                }
                            }
                        } else {
                            AccessDecision {
                                allowed: true,
                                license_id: Some(license_id),
                                access_grant_id: Some(grant_id),
                                grant_type: Some(grant_type.as_str().to_string()),
                                reason: None,
                                valid_until: grant_valid_until.or(license_valid_until),
                                remaining_downloads: None,
                                remaining_api_calls: None,
                            }
                        }
                    }
                    AccessGrantType::Api => {
                        if let Some(limit) = max_api_calls {
                            let remaining = limit.saturating_sub(used_api_calls);
                            if remaining <= 0 {
                                AccessDecision {
                                    allowed: false,
                                    license_id: Some(license_id),
                                    access_grant_id: Some(grant_id),
                                    grant_type: Some(grant_type.as_str().to_string()),
                                    reason: Some("api_limit_exceeded".to_string()),
                                    valid_until: grant_valid_until.or(license_valid_until),
                                    remaining_downloads: None,
                                    remaining_api_calls: Some(0),
                                }
                            } else {
                                AccessDecision {
                                    allowed: true,
                                    license_id: Some(license_id),
                                    access_grant_id: Some(grant_id),
                                    grant_type: Some(grant_type.as_str().to_string()),
                                    reason: None,
                                    valid_until: grant_valid_until.or(license_valid_until),
                                    remaining_downloads: None,
                                    remaining_api_calls: Some(remaining),
                                }
                            }
                        } else {
                            AccessDecision {
                                allowed: true,
                                license_id: Some(license_id),
                                access_grant_id: Some(grant_id),
                                grant_type: Some(grant_type.as_str().to_string()),
                                reason: None,
                                valid_until: grant_valid_until.or(license_valid_until),
                                remaining_downloads: None,
                                remaining_api_calls: None,
                            }
                        }
                    }
                }
            }
        } else {
            AccessDecision {
                allowed: false,
                license_id: None,
                access_grant_id: None,
                grant_type: Some(grant_type.as_str().to_string()),
                reason: Some("no_grant".to_string()),
                valid_until: None,
                remaining_downloads: None,
                remaining_api_calls: None,
            }
        };

        if let Some(redis) = &self.redis {
            let _ = redis
                .set_json_ex(&key, &decision, Duration::from_secs(45))
                .await;
        }

        Ok(decision)
    }

    pub async fn create_license_token(
        &self,
        buyer_id: Uuid,
        license_id: Uuid,
        access_grant_id: Option<Uuid>,
        token_type: LicenseTokenType,
        scopes: Vec<String>,
    ) -> AppLicenseResult<CreateTokenResponse> {
        if !self.config.token_enabled {
            return Err(AppLicenseError::Forbidden);
        }

        let rate_key = self.token_issue_rate_key(buyer_id, license_id);
        if let Some(redis) = &self.redis {
            let current = redis
                .incr_with_ttl(&rate_key, Duration::from_secs(60))
                .await
                .map_err(|_| AppLicenseError::Internal)?;
            if current > 20 {
                return Err(AppLicenseError::Conflict(
                    "token issue rate limited".to_string(),
                ));
            }
        }

        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(|_| AppLicenseError::Internal)?;
        let license_row = sqlx::query(
            "SELECT id, status::text AS status, buyer_id FROM licenses WHERE id=$1 FOR UPDATE",
        )
        .bind(license_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|_| AppLicenseError::Internal)?
        .ok_or(AppLicenseError::NotFound)?;
        let license_status: String = license_row
            .try_get("status")
            .map_err(|_| AppLicenseError::Internal)?;
        let license_buyer_id: Uuid = license_row
            .try_get("buyer_id")
            .map_err(|_| AppLicenseError::Internal)?;
        if license_buyer_id != buyer_id {
            return Err(AppLicenseError::Forbidden);
        }
        if license_status != "active" {
            return Err(AppLicenseError::Unprocessable(
                "license not active".to_string(),
            ));
        }

        if let Some(grant_id) = access_grant_id {
            let grant_status: Option<String> = sqlx::query_scalar(
                "SELECT status::text FROM access_grants WHERE id=$1 AND license_id=$2",
            )
            .bind(grant_id)
            .bind(license_id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(|_| AppLicenseError::Internal)?;
            match grant_status.as_deref() {
                Some("active") => {}
                Some(_) => {
                    return Err(AppLicenseError::Unprocessable(
                        "access grant not active".to_string(),
                    ));
                }
                None => return Err(AppLicenseError::NotFound),
            }
        }

        let raw_token = self.generate_raw_token();
        let token_hash = self.hash_token(&raw_token)?;
        let token_prefix = make_token_prefix(&self.config.token.prefix, &raw_token);
        let token_hint = make_token_hint(&raw_token);
        let token_id = Uuid::now_v7();

        let expires_at = if self.config.token.default_ttl_days > 0 {
            Some(
                OffsetDateTime::now_utc()
                    + time::Duration::days(self.config.token.default_ttl_days),
            )
        } else {
            None
        };

        sqlx::query(
            r#"INSERT INTO license_tokens (
                id, license_id, access_grant_id, buyer_id,
                token_type, status, token_prefix, token_hash, token_hint,
                scopes, expires_at, created_at, updated_at
            ) VALUES (
                $1,$2,$3,$4,
                $5::license_token_type,'active',$6,$7,$8,
                $9,$10,NOW(),NOW()
            )"#,
        )
        .bind(token_id)
        .bind(license_id)
        .bind(access_grant_id)
        .bind(buyer_id)
        .bind(match token_type {
            LicenseTokenType::LicenseAccess => "license_access",
            LicenseTokenType::ApiAccess => "api_access",
        })
        .bind(&token_prefix)
        .bind(&token_hash)
        .bind(token_hint.clone())
        .bind(&scopes)
        .bind(expires_at)
        .execute(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;

        self.insert_license_event_in_tx(
            &mut tx,
            Some(license_id),
            access_grant_id,
            Some(token_id),
            None,
            None,
            Some(buyer_id),
            Some("buyer"),
            "license_token_issued",
            None,
            Some("active"),
            None,
            json!({"token_prefix": token_prefix}),
            None,
            None,
            None,
        )
        .await?;

        self.insert_audit_log_in_tx(
            &mut tx,
            Some(buyer_id),
            Some("buyer"),
            "license_token.issued",
            "license_token",
            Some(token_id),
            None,
            None,
            json!({
                "license_id": license_id,
                "access_grant_id": access_grant_id,
                "license_token_id": token_id,
                "buyer_id": buyer_id,
                "token_prefix": token_prefix,
            }),
            hash_event("license_token.issued", &[token_id.to_string()]),
        )
        .await?;

        self.insert_outbox_in_tx(
            &mut tx,
            "license_token.issued.v1",
            "license_token",
            Some(token_id),
            Some(buyer_id),
            None,
            None,
            json!({
                "license_token_id": token_id,
                "license_id": license_id,
                "access_grant_id": access_grant_id,
                "buyer_id": buyer_id,
                "token_type": match token_type {
                    LicenseTokenType::LicenseAccess => "license_access",
                    LicenseTokenType::ApiAccess => "api_access",
                },
                "token_prefix": token_prefix,
                "expires_at": expires_at,
            }),
        )
        .await?;

        tx.commit().await.map_err(|_| AppLicenseError::Internal)?;

        Ok(CreateTokenResponse {
            license_token_id: token_id,
            token_type: match token_type {
                LicenseTokenType::LicenseAccess => "license_access".to_string(),
                LicenseTokenType::ApiAccess => "api_access".to_string(),
            },
            token: raw_token,
            token_prefix,
            expires_at,
        })
    }

    pub async fn list_tokens_for_buyer(
        &self,
        buyer_id: Uuid,
        page: i64,
        page_size: i64,
    ) -> AppLicenseResult<Vec<LicenseTokenSummary>> {
        let page = page.max(1);
        let page_size = page_size.clamp(1, 100);
        let offset = (page - 1) * page_size;
        let rows = sqlx::query(
            r#"SELECT id, license_id, access_grant_id, buyer_id, token_type::text AS token_type,
                      status::text AS status, token_prefix, token_hint, scopes, expires_at,
                      last_used_at, created_at, updated_at
               FROM license_tokens
               WHERE buyer_id=$1
               ORDER BY created_at DESC LIMIT $2 OFFSET $3"#,
        )
        .bind(buyer_id)
        .bind(page_size)
        .bind(offset)
        .fetch_all(&self.pool)
        .await
        .map_err(|_| AppLicenseError::Internal)?;

        let mut out = Vec::with_capacity(rows.len());
        for row in rows {
            out.push(row_to_token_summary(&row)?);
        }
        Ok(out)
    }

    pub async fn revoke_token(
        &self,
        actor_user_id: Uuid,
        token_id: Uuid,
        reason: Option<String>,
        is_admin: bool,
    ) -> AppLicenseResult<LicenseTokenSummary> {
        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(|_| AppLicenseError::Internal)?;
        let row = sqlx::query(
            "SELECT id, buyer_id, license_id, status::text AS status FROM license_tokens WHERE id=$1 FOR UPDATE",
        )
        .bind(token_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|_| AppLicenseError::Internal)?
        .ok_or(AppLicenseError::NotFound)?;
        let buyer_id: Uuid = row
            .try_get("buyer_id")
            .map_err(|_| AppLicenseError::Internal)?;
        let license_id: Uuid = row
            .try_get("license_id")
            .map_err(|_| AppLicenseError::Internal)?;
        let status: String = row
            .try_get("status")
            .map_err(|_| AppLicenseError::Internal)?;

        if !is_admin && buyer_id != actor_user_id {
            return Err(AppLicenseError::Forbidden);
        }
        if status != "active" {
            return Err(AppLicenseError::Unprocessable(
                "token not active".to_string(),
            ));
        }

        sqlx::query(
            "UPDATE license_tokens SET status='revoked', revoked_at=NOW(), revoked_by=$2, revoke_reason=$3, updated_at=NOW() WHERE id=$1",
        )
        .bind(token_id)
        .bind(actor_user_id)
        .bind(reason.as_deref())
        .execute(&mut *tx)
        .await
        .map_err(|_| AppLicenseError::Internal)?;

        self.insert_outbox_in_tx(
            &mut tx,
            "license_token.revoked.v1",
            "license_token",
            Some(token_id),
            Some(actor_user_id),
            None,
            None,
            json!({"license_token_id": token_id, "license_id": license_id, "reason": reason}),
        )
        .await?;

        tx.commit().await.map_err(|_| AppLicenseError::Internal)?;

        self.invalidate_token_introspection_cache(token_id).await;
        self.get_token(token_id).await
    }

    pub async fn rotate_token(
        &self,
        actor_user_id: Uuid,
        token_id: Uuid,
        is_admin: bool,
    ) -> AppLicenseResult<CreateTokenResponse> {
        let old = self.get_token(token_id).await?;
        if !is_admin && old.buyer_id != actor_user_id {
            return Err(AppLicenseError::Forbidden);
        }

        let _ = self
            .revoke_token(
                actor_user_id,
                token_id,
                Some("rotated".to_string()),
                is_admin,
            )
            .await?;

        let token_type = if old.token_type == "api_access" {
            LicenseTokenType::ApiAccess
        } else {
            LicenseTokenType::LicenseAccess
        };

        self.create_license_token(
            old.buyer_id,
            old.license_id,
            old.access_grant_id,
            token_type,
            old.scopes,
        )
        .await
    }

    pub async fn introspect_license_token(
        &self,
        raw_token: SecretString,
    ) -> AppLicenseResult<TokenIntrospectionResult> {
        let token_hash = self.hash_token(raw_token.expose_secret())?;
        let cache_key = self.token_introspection_cache_key_by_hash(&token_hash);
        if let Some(redis) = &self.redis
            && let Ok(Some(cached)) = redis.get_json::<TokenIntrospectionResult>(&cache_key).await
        {
            return Ok(cached);
        }

        let row = sqlx::query(
            r#"
            SELECT t.id AS token_id, t.status::text AS token_status, t.scopes,
                   t.expires_at, t.buyer_id,
                   t.license_id, t.access_grant_id,
                   t.token_hash,
                   l.status::text AS license_status,
                   g.status::text AS grant_status,
                   g.asset_version_id
            FROM license_tokens t
            JOIN licenses l ON l.id = t.license_id
            LEFT JOIN access_grants g ON g.id = t.access_grant_id
            WHERE t.token_hash = $1
            LIMIT 1
            "#,
        )
        .bind(&token_hash)
        .fetch_optional(&self.pool)
        .await
        .map_err(|_| AppLicenseError::Internal)?;

        let now = OffsetDateTime::now_utc();
        let result = if let Some(row) = row {
            let stored_hash: String = row
                .try_get("token_hash")
                .map_err(|_| AppLicenseError::Internal)?;
            if stored_hash
                .as_bytes()
                .ct_eq(token_hash.as_bytes())
                .unwrap_u8()
                != 1
            {
                TokenIntrospectionResult {
                    active: false,
                    scopes: vec![],
                    buyer_id: None,
                    asset_version_id: None,
                    license_id: None,
                    access_grant_id: None,
                    exp: None,
                }
            } else {
                let token_status: String = row
                    .try_get("token_status")
                    .map_err(|_| AppLicenseError::Internal)?;
                let license_status: String = row
                    .try_get("license_status")
                    .map_err(|_| AppLicenseError::Internal)?;
                let grant_status: Option<String> = row
                    .try_get("grant_status")
                    .map_err(|_| AppLicenseError::Internal)?;
                let expires_at: Option<OffsetDateTime> = row
                    .try_get("expires_at")
                    .map_err(|_| AppLicenseError::Internal)?;
                let active = token_status == "active"
                    && license_status == "active"
                    && grant_status.as_deref().unwrap_or("active") == "active"
                    && expires_at.is_none_or(|exp| now < exp);
                TokenIntrospectionResult {
                    active,
                    scopes: row
                        .try_get("scopes")
                        .map_err(|_| AppLicenseError::Internal)?,
                    buyer_id: row
                        .try_get("buyer_id")
                        .map_err(|_| AppLicenseError::Internal)?,
                    asset_version_id: row.try_get("asset_version_id").ok(),
                    license_id: row.try_get("license_id").ok(),
                    access_grant_id: row.try_get("access_grant_id").ok(),
                    exp: expires_at.map(|exp| exp.unix_timestamp()),
                }
            }
        } else {
            TokenIntrospectionResult {
                active: false,
                scopes: vec![],
                buyer_id: None,
                asset_version_id: None,
                license_id: None,
                access_grant_id: None,
                exp: None,
            }
        };

        if let Some(redis) = &self.redis {
            let _ = redis
                .set_json_ex(&cache_key, &result, Duration::from_secs(30))
                .await;
        }

        Ok(result)
    }

    pub async fn process_expired_licenses_once(&self, limit: i64) -> AppLicenseResult<usize> {
        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(|_| AppLicenseError::Internal)?;
        let rows = sqlx::query(
            r#"SELECT id, buyer_id, status::text AS status
               FROM licenses
               WHERE status IN ('active','suspended')
                 AND valid_until IS NOT NULL
                 AND valid_until < NOW()
               ORDER BY valid_until ASC
               FOR UPDATE SKIP LOCKED
               LIMIT $1"#,
        )
        .bind(limit)
        .fetch_all(&mut *tx)
        .await
        .map_err(|_| AppLicenseError::Internal)?;

        if rows.is_empty() {
            tx.commit().await.map_err(|_| AppLicenseError::Internal)?;
            return Ok(0);
        }

        for row in &rows {
            let license_id: Uuid = row.try_get("id").map_err(|_| AppLicenseError::Internal)?;
            let buyer_id: Uuid = row
                .try_get("buyer_id")
                .map_err(|_| AppLicenseError::Internal)?;
            let from_status: String = row
                .try_get("status")
                .map_err(|_| AppLicenseError::Internal)?;

            sqlx::query(
                "UPDATE licenses SET status='expired', expired_at=NOW(), updated_at=NOW() WHERE id=$1",
            )
            .bind(license_id)
            .execute(&mut *tx)
            .await
            .map_err(|_| AppLicenseError::Internal)?;

            sqlx::query(
                "UPDATE access_grants SET status='expired', expired_at=NOW(), updated_at=NOW() WHERE license_id=$1 AND status IN ('active','suspended')",
            )
            .bind(license_id)
            .execute(&mut *tx)
            .await
            .map_err(|_| AppLicenseError::Internal)?;

            sqlx::query(
                "UPDATE license_tokens SET status='expired', updated_at=NOW() WHERE license_id=$1 AND status='active'",
            )
            .bind(license_id)
            .execute(&mut *tx)
            .await
            .map_err(|_| AppLicenseError::Internal)?;

            self.insert_license_event_in_tx(
                &mut tx,
                Some(license_id),
                None,
                None,
                None,
                None,
                None,
                Some("system"),
                "license_expired",
                Some(&from_status),
                Some("expired"),
                None,
                json!({}),
                None,
                None,
                None,
            )
            .await?;

            self.insert_audit_log_in_tx(
                &mut tx,
                None,
                Some("system"),
                "license.expired",
                "license",
                Some(license_id),
                None,
                None,
                json!({
                    "license_id": license_id,
                    "from_status": from_status,
                    "to_status": "expired",
                }),
                hash_event("license.expired", &[license_id.to_string()]),
            )
            .await?;

            self.insert_outbox_in_tx(
                &mut tx,
                "license.expired.v1",
                "license",
                Some(license_id),
                None,
                None,
                None,
                json!({"license_id": license_id}),
            )
            .await?;

            self.insert_outbox_in_tx(
                &mut tx,
                "access_grant.expired.v1",
                "license",
                Some(license_id),
                None,
                None,
                None,
                json!({"license_id": license_id}),
            )
            .await?;

            self.insert_outbox_in_tx(
                &mut tx,
                "license_token.expired.v1",
                "license",
                Some(license_id),
                None,
                None,
                None,
                json!({"license_id": license_id}),
            )
            .await?;

            self.invalidate_for_license(license_id, buyer_id).await;
            self.bump_revocation_version_cache(license_id).await;
        }

        tx.commit().await.map_err(|_| AppLicenseError::Internal)?;
        Ok(rows.len())
    }

    #[allow(clippy::too_many_arguments)]
    async fn transition_license_status(
        &self,
        admin_id: Uuid,
        license_id: Uuid,
        expected_from: &str,
        to_status: &str,
        audit_action: &str,
        event_type: &str,
        reason: Option<String>,
        request_id: Option<String>,
        correlation_id: Option<String>,
        bump_version: bool,
    ) -> AppLicenseResult<LicenseSummary> {
        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(|_| AppLicenseError::Internal)?;
        let row = sqlx::query(
            "SELECT id, status::text AS status, valid_until, buyer_id FROM licenses WHERE id=$1 FOR UPDATE",
        )
        .bind(license_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|_| AppLicenseError::Internal)?
        .ok_or(AppLicenseError::NotFound)?;
        let from_status: String = row
            .try_get("status")
            .map_err(|_| AppLicenseError::Internal)?;
        let valid_until: Option<OffsetDateTime> = row
            .try_get("valid_until")
            .map_err(|_| AppLicenseError::Internal)?;
        let buyer_id: Uuid = row
            .try_get("buyer_id")
            .map_err(|_| AppLicenseError::Internal)?;

        if from_status != expected_from {
            return Err(AppLicenseError::Unprocessable(format!(
                "license status must be {expected_from}, got {from_status}"
            )));
        }

        if to_status == "active" && valid_until.is_some_and(|v| OffsetDateTime::now_utc() >= v) {
            return Err(AppLicenseError::Unprocessable(
                "license already expired".to_string(),
            ));
        }

        ensure_license_transition(
            parse_license_status(&from_status)?,
            parse_license_status(to_status)?,
        )
        .map_err(|e| AppLicenseError::Unprocessable(e.to_string()))?;

        match to_status {
            "suspended" => {
                sqlx::query(
                    "UPDATE licenses SET status='suspended', suspended_at=NOW(), suspended_by=$2, suspend_reason=$3, updated_at=NOW() WHERE id=$1",
                )
                .bind(license_id)
                .bind(admin_id)
                .bind(reason.as_deref())
                .execute(&mut *tx)
                .await
                .map_err(|_| AppLicenseError::Internal)?;
                sqlx::query(
                    "UPDATE access_grants SET status='suspended', suspended_at=NOW(), suspended_by=$2, suspend_reason=$3, updated_at=NOW() WHERE license_id=$1 AND status='active'",
                )
                .bind(license_id)
                .bind(admin_id)
                .bind(reason.as_deref())
                .execute(&mut *tx)
                .await
                .map_err(|_| AppLicenseError::Internal)?;
            }
            "active" => {
                sqlx::query(
                    "UPDATE licenses SET status='active', suspended_at=NULL, suspended_by=NULL, suspend_reason=NULL, updated_at=NOW() WHERE id=$1",
                )
                .bind(license_id)
                .execute(&mut *tx)
                .await
                .map_err(|_| AppLicenseError::Internal)?;
                sqlx::query(
                    "UPDATE access_grants SET status='active', suspended_at=NULL, suspended_by=NULL, suspend_reason=NULL, updated_at=NOW() WHERE license_id=$1 AND status='suspended'",
                )
                .bind(license_id)
                .execute(&mut *tx)
                .await
                .map_err(|_| AppLicenseError::Internal)?;
            }
            _ => {
                return Err(AppLicenseError::InvalidInput(
                    "unsupported license status transition".to_string(),
                ));
            }
        }

        self.insert_license_event_in_tx(
            &mut tx,
            Some(license_id),
            None,
            None,
            None,
            None,
            Some(admin_id),
            Some("admin"),
            event_type,
            Some(&from_status),
            Some(to_status),
            reason.as_deref(),
            json!({}),
            None,
            request_id.as_deref(),
            correlation_id.as_deref(),
        )
        .await?;

        self.insert_audit_log_in_tx(
            &mut tx,
            Some(admin_id),
            Some("admin"),
            audit_action,
            "license",
            Some(license_id),
            request_id.as_deref(),
            correlation_id.as_deref(),
            json!({"license_id": license_id, "from_status": from_status, "to_status": to_status, "reason": reason}),
            hash_event(audit_action, &[license_id.to_string()]),
        )
        .await?;

        self.insert_outbox_in_tx(
            &mut tx,
            &format!("{audit_action}.v1"),
            "license",
            Some(license_id),
            Some(admin_id),
            correlation_id.as_deref(),
            request_id.as_deref().and_then(parse_uuid_opt),
            json!({"license_id": license_id, "from_status": from_status, "to_status": to_status, "reason": reason}),
        )
        .await?;

        if bump_version {
            sqlx::query("UPDATE licenses SET version=version+1 WHERE id=$1")
                .bind(license_id)
                .execute(&mut *tx)
                .await
                .map_err(|_| AppLicenseError::Internal)?;
        }

        tx.commit().await.map_err(|_| AppLicenseError::Internal)?;
        if to_status == "suspended" {
            self.bump_revocation_version_cache(license_id).await;
        }
        self.invalidate_for_license(license_id, buyer_id).await;
        self.get_license_admin(license_id).await
    }

    #[allow(clippy::too_many_arguments)]
    async fn transition_grant_status(
        &self,
        admin_id: Uuid,
        grant_id: Uuid,
        expected_from: &str,
        to_status: &str,
        audit_action: &str,
        event_type: &str,
        reason: Option<String>,
        request_id: Option<String>,
        correlation_id: Option<String>,
    ) -> AppLicenseResult<AccessGrantSummary> {
        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(|_| AppLicenseError::Internal)?;
        let row = sqlx::query(
            "SELECT id, license_id, buyer_id, status::text AS status FROM access_grants WHERE id=$1 FOR UPDATE",
        )
        .bind(grant_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|_| AppLicenseError::Internal)?
        .ok_or(AppLicenseError::NotFound)?;

        let from_status: String = row
            .try_get("status")
            .map_err(|_| AppLicenseError::Internal)?;
        let license_id: Uuid = row
            .try_get("license_id")
            .map_err(|_| AppLicenseError::Internal)?;
        let buyer_id: Uuid = row
            .try_get("buyer_id")
            .map_err(|_| AppLicenseError::Internal)?;

        if expected_from == "active_or_suspended" {
            if from_status != "active" && from_status != "suspended" {
                return Err(AppLicenseError::Unprocessable(format!(
                    "grant status must be active or suspended, got {from_status}"
                )));
            }
        } else if from_status != expected_from {
            return Err(AppLicenseError::Unprocessable(format!(
                "grant status must be {expected_from}, got {from_status}"
            )));
        }

        ensure_access_grant_transition(
            parse_grant_status(&from_status)?,
            parse_grant_status(to_status)?,
        )
        .map_err(|e| AppLicenseError::Unprocessable(e.to_string()))?;

        match to_status {
            "suspended" => {
                sqlx::query(
                    "UPDATE access_grants SET status='suspended', suspended_at=NOW(), suspended_by=$2, suspend_reason=$3, updated_at=NOW() WHERE id=$1",
                )
                .bind(grant_id)
                .bind(admin_id)
                .bind(reason.as_deref())
                .execute(&mut *tx)
                .await
                .map_err(|_| AppLicenseError::Internal)?;
            }
            "active" => {
                sqlx::query(
                    "UPDATE access_grants SET status='active', suspended_at=NULL, suspended_by=NULL, suspend_reason=NULL, updated_at=NOW() WHERE id=$1",
                )
                .bind(grant_id)
                .execute(&mut *tx)
                .await
                .map_err(|_| AppLicenseError::Internal)?;
            }
            "revoked" => {
                sqlx::query(
                    "UPDATE access_grants SET status='revoked', revoked_at=NOW(), revoked_by=$2, revoke_reason=$3, updated_at=NOW() WHERE id=$1",
                )
                .bind(grant_id)
                .bind(admin_id)
                .bind(reason.as_deref())
                .execute(&mut *tx)
                .await
                .map_err(|_| AppLicenseError::Internal)?;
            }
            _ => {
                return Err(AppLicenseError::InvalidInput(
                    "invalid to_status".to_string(),
                ));
            }
        }

        self.insert_license_event_in_tx(
            &mut tx,
            Some(license_id),
            Some(grant_id),
            None,
            None,
            None,
            Some(admin_id),
            Some("admin"),
            event_type,
            Some(&from_status),
            Some(to_status),
            reason.as_deref(),
            json!({}),
            None,
            request_id.as_deref(),
            correlation_id.as_deref(),
        )
        .await?;

        self.insert_audit_log_in_tx(
            &mut tx,
            Some(admin_id),
            Some("admin"),
            audit_action,
            "access_grant",
            Some(grant_id),
            request_id.as_deref(),
            correlation_id.as_deref(),
            json!({
                "access_grant_id": grant_id,
                "license_id": license_id,
                "from_status": from_status,
                "to_status": to_status,
                "reason": reason,
            }),
            hash_event(audit_action, &[grant_id.to_string()]),
        )
        .await?;

        self.insert_outbox_in_tx(
            &mut tx,
            &format!("{audit_action}.v1"),
            "access_grant",
            Some(grant_id),
            Some(admin_id),
            correlation_id.as_deref(),
            request_id.as_deref().and_then(parse_uuid_opt),
            json!({
                "access_grant_id": grant_id,
                "license_id": license_id,
                "from_status": from_status,
                "to_status": to_status,
                "reason": reason,
            }),
        )
        .await?;

        tx.commit().await.map_err(|_| AppLicenseError::Internal)?;
        if to_status == "suspended" || to_status == "revoked" {
            self.invalidate_for_license(license_id, buyer_id).await;
        }
        self.get_access_grant_admin(grant_id).await
    }

    async fn get_token(&self, token_id: Uuid) -> AppLicenseResult<LicenseTokenSummary> {
        let row = sqlx::query(
            r#"SELECT id, license_id, access_grant_id, buyer_id, token_type::text AS token_type,
                      status::text AS status, token_prefix, token_hint, scopes, expires_at,
                      last_used_at, created_at, updated_at
               FROM license_tokens
               WHERE id=$1 LIMIT 1"#,
        )
        .bind(token_id)
        .fetch_optional(&self.pool)
        .await
        .map_err(|_| AppLicenseError::Internal)?
        .ok_or(AppLicenseError::NotFound)?;
        row_to_token_summary(&row)
    }

    async fn invalidate_buyer_license_lists(&self, buyer_id: Uuid) {
        if let Some(redis) = &self.redis {
            let _ = redis
                .cleanup_runtime_keys(&[&format!("buyer:{buyer_id}:licenses:*")])
                .await;
        }
    }

    async fn invalidate_for_license(&self, license_id: Uuid, buyer_id: Uuid) {
        if let Some(redis) = &self.redis {
            let _ = redis.del(&self.summary_cache_key(license_id)).await;
            let _ = redis
                .cleanup_runtime_keys(&[
                    &format!("buyer:{buyer_id}:licenses:*"),
                    "access:grant_check:*",
                    "license:token:introspect:*",
                ])
                .await;
        }
    }

    async fn bump_revocation_version_cache(&self, license_id: Uuid) {
        if let Some(redis) = &self.redis {
            let _ = redis
                .incr_with_ttl(
                    &self.revocation_version_key(license_id),
                    Duration::from_secs(60 * 60 * 24 * 30),
                )
                .await;
        }
    }

    async fn invalidate_token_introspection_cache(&self, token_id: Uuid) {
        if let Some(redis) = &self.redis {
            let _ = redis
                .cleanup_runtime_keys(&[
                    "license:token:introspect:*",
                    &format!("license:token:{token_id}:*"),
                ])
                .await;
        }
    }

    fn summary_cache_key(&self, license_id: Uuid) -> String {
        format!("license:{license_id}:summary")
    }

    fn buyer_list_cache_key(
        &self,
        buyer_id: Uuid,
        status: Option<&str>,
        page: i64,
        page_size: i64,
    ) -> String {
        let status_key = status.unwrap_or("all");
        let filter_hash = format!("{:x}", Sha256::digest(status_key.as_bytes()));
        format!(
            "buyer:{buyer_id}:licenses:status:{status_key}:page:{page}:size:{page_size}:filter:{filter_hash}"
        )
    }

    fn grant_check_cache_key(
        &self,
        buyer_id: Uuid,
        asset_version_id: Uuid,
        grant_type: &str,
    ) -> String {
        format!("access:grant_check:{buyer_id}:{asset_version_id}:{grant_type}")
    }

    fn issue_lock_key(&self, order_id: Uuid) -> String {
        format!("license:issue_lock:{order_id}")
    }

    fn token_issue_rate_key(&self, buyer_id: Uuid, license_id: Uuid) -> String {
        format!("rate:license_token:issue:{buyer_id}:{license_id}")
    }

    fn token_introspection_cache_key_by_hash(&self, token_hash: &str) -> String {
        format!("license:token:introspect:{token_hash}")
    }

    fn revocation_version_key(&self, license_id: Uuid) -> String {
        format!("license:{license_id}:revocation_version")
    }

    fn generate_raw_token(&self) -> String {
        let mut bytes = [0u8; 32];
        OsRng.fill_bytes(&mut bytes);
        let encoded = Base64UrlUnpadded::encode_string(&bytes);
        format!("{}_{}", self.config.token.prefix, encoded)
    }

    fn hash_token(&self, raw_token: &str) -> AppLicenseResult<String> {
        let pepper = self.config.token.pepper.expose_secret();
        if pepper.trim().is_empty() {
            return Err(AppLicenseError::Internal);
        }
        let mut mac =
            HmacSha256::new_from_slice(pepper.as_bytes()).map_err(|_| AppLicenseError::Internal)?;
        mac.update(raw_token.as_bytes());
        let bytes = mac.finalize().into_bytes();
        Ok(hex::encode(bytes))
    }

    async fn release_issue_lock(&self, key: &str) {
        if let Some(redis) = &self.redis {
            let _ = redis.del(key).await;
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn insert_outbox_in_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        event_type: &str,
        aggregate_type: &str,
        aggregate_id: Option<Uuid>,
        actor_user_id: Option<Uuid>,
        correlation_id: Option<&str>,
        causation_id: Option<Uuid>,
        payload: serde_json::Value,
    ) -> AppLicenseResult<()> {
        let subject = format!("hermes.{}.{}", self.env, event_type);
        sqlx::query(
            r#"
            INSERT INTO outbox_events (
                id, event_type, event_version, subject, aggregate_type, aggregate_id, actor_user_id,
                correlation_id, causation_id, payload, metadata, status, attempts, max_attempts,
                next_attempt_at, occurred_at, created_at, updated_at
            ) VALUES (
                $1, $2, 1, $3, $4, $5, $6,
                $7, $8, $9, '{}'::jsonb, 'pending', 0, 10,
                NOW(), NOW(), NOW(), NOW()
            )
            "#,
        )
        .bind(Uuid::now_v7())
        .bind(event_type)
        .bind(subject)
        .bind(aggregate_type)
        .bind(aggregate_id)
        .bind(actor_user_id)
        .bind(correlation_id)
        .bind(causation_id)
        .bind(payload)
        .execute(&mut **tx)
        .await
        .map_err(|_| AppLicenseError::Internal)?;

        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    async fn insert_audit_log_in_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        actor_user_id: Option<Uuid>,
        actor_role: Option<&str>,
        action: &str,
        resource_type: &str,
        resource_id: Option<Uuid>,
        request_id: Option<&str>,
        correlation_id: Option<&str>,
        payload: serde_json::Value,
        event_hash: String,
    ) -> AppLicenseResult<()> {
        sqlx::query(
            r#"
            INSERT INTO audit_logs (
                id, actor_user_id, actor_role, action, resource_type, resource_id,
                request_id, correlation_id, payload, event_hash, created_at
            ) VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,NOW())
            ON CONFLICT (event_hash) DO NOTHING
            RETURNING id
            "#,
        )
        .bind(Uuid::now_v7())
        .bind(actor_user_id)
        .bind(actor_role)
        .bind(action)
        .bind(resource_type)
        .bind(resource_id)
        .bind(request_id)
        .bind(correlation_id)
        .bind(payload)
        .bind(event_hash)
        .fetch_optional(&mut **tx)
        .await
        .map_err(|_| AppLicenseError::Internal)?;
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    async fn insert_license_event_in_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        license_id: Option<Uuid>,
        access_grant_id: Option<Uuid>,
        license_token_id: Option<Uuid>,
        order_id: Option<Uuid>,
        order_item_id: Option<Uuid>,
        actor_id: Option<Uuid>,
        actor_role: Option<&str>,
        event_type: &str,
        from_status: Option<&str>,
        to_status: Option<&str>,
        comment: Option<&str>,
        metadata: serde_json::Value,
        source_event_id: Option<Uuid>,
        request_id: Option<&str>,
        correlation_id: Option<&str>,
    ) -> AppLicenseResult<()> {
        let event_hash = hash_event(
            event_type,
            &[
                license_id.map(|v| v.to_string()).unwrap_or_default(),
                access_grant_id.map(|v| v.to_string()).unwrap_or_default(),
                license_token_id.map(|v| v.to_string()).unwrap_or_default(),
                order_id.map(|v| v.to_string()).unwrap_or_default(),
                order_item_id.map(|v| v.to_string()).unwrap_or_default(),
                from_status.unwrap_or_default().to_string(),
                to_status.unwrap_or_default().to_string(),
                request_id.unwrap_or_default().to_string(),
            ],
        );

        sqlx::query(
            r#"
            INSERT INTO license_events (
                id, license_id, access_grant_id, license_token_id, order_id, order_item_id,
                actor_id, actor_role, event_type, from_status, to_status,
                comment, metadata, event_hash, source_event_id, request_id, correlation_id, created_at
            ) VALUES (
                $1,$2,$3,$4,$5,$6,
                $7,$8,$9::license_event_type,$10,$11,
                $12,$13,$14,$15,$16,$17,NOW()
            )
            ON CONFLICT (event_hash) DO NOTHING
            RETURNING id
            "#,
        )
        .bind(Uuid::now_v7())
        .bind(license_id)
        .bind(access_grant_id)
        .bind(license_token_id)
        .bind(order_id)
        .bind(order_item_id)
        .bind(actor_id)
        .bind(actor_role)
        .bind(event_type)
        .bind(from_status)
        .bind(to_status)
        .bind(comment)
        .bind(metadata)
        .bind(event_hash)
        .bind(source_event_id)
        .bind(request_id.and_then(parse_uuid_opt))
        .bind(correlation_id.and_then(parse_uuid_opt))
        .fetch_optional(&mut **tx)
        .await
        .map_err(map_sqlx_error)?;

        Ok(())
    }
}

trait RedisJsonExt {
    async fn set_json_ex<T: Serialize + Sync>(
        &self,
        key: &str,
        value: &T,
        ttl: Duration,
    ) -> Result<(), infra_redis::InfraRedisError>;
}

impl RedisJsonExt for RedisState {
    async fn set_json_ex<T: Serialize + Sync>(
        &self,
        key: &str,
        value: &T,
        ttl: Duration,
    ) -> Result<(), infra_redis::InfraRedisError> {
        let raw = serde_json::to_string(value).map_err(infra_redis::InfraRedisError::from)?;
        self.set_string_ex(key, &raw, ttl).await
    }
}

fn map_sqlx_error(err: sqlx::Error) -> AppLicenseError {
    if let sqlx::Error::Database(db_err) = &err {
        let msg = db_err.message();
        if msg.contains("uq_licenses_order_item")
            || msg.contains("uq_access_grants_license_type")
            || msg.contains("uq_license_tokens_hash")
        {
            return AppLicenseError::Conflict(msg.to_string());
        }
    }
    AppLicenseError::Internal
}

fn generate_license_no() -> String {
    format!(
        "LIC{}{}",
        OffsetDateTime::now_utc().unix_timestamp(),
        Uuid::now_v7().as_simple()
    )
}

fn generate_grant_no() -> String {
    format!(
        "GRT{}{}",
        OffsetDateTime::now_utc().unix_timestamp(),
        Uuid::now_v7().as_simple()
    )
}

fn hash_event(action: &str, parts: &[String]) -> String {
    let mut input = String::from(action);
    for part in parts {
        input.push(':');
        input.push_str(part);
    }
    format!("{:x}", Sha256::digest(input.as_bytes()))
}

fn parse_uuid_opt(value: &str) -> Option<Uuid> {
    Uuid::parse_str(value).ok()
}

fn parse_delivery_mode(raw: &str) -> AppLicenseResult<DeliveryMode> {
    match raw {
        "download" => Ok(DeliveryMode::Download),
        "api" => Ok(DeliveryMode::Api),
        "download_and_api" => Ok(DeliveryMode::DownloadAndApi),
        _ => Err(AppLicenseError::InvalidInput(format!(
            "invalid delivery_mode: {raw}"
        ))),
    }
}

fn parse_license_status(raw: &str) -> AppLicenseResult<LicenseStatus> {
    match raw {
        "pending_issue" => Ok(LicenseStatus::PendingIssue),
        "active" => Ok(LicenseStatus::Active),
        "suspended" => Ok(LicenseStatus::Suspended),
        "revoked" => Ok(LicenseStatus::Revoked),
        "expired" => Ok(LicenseStatus::Expired),
        "cancelled" => Ok(LicenseStatus::Cancelled),
        _ => Err(AppLicenseError::Internal),
    }
}

fn parse_grant_status(raw: &str) -> AppLicenseResult<AccessGrantStatus> {
    match raw {
        "active" => Ok(AccessGrantStatus::Active),
        "suspended" => Ok(AccessGrantStatus::Suspended),
        "revoked" => Ok(AccessGrantStatus::Revoked),
        "expired" => Ok(AccessGrantStatus::Expired),
        _ => Err(AppLicenseError::Internal),
    }
}

fn row_to_license_summary(row: &sqlx::postgres::PgRow) -> AppLicenseResult<LicenseSummary> {
    Ok(LicenseSummary {
        id: row.try_get("id").map_err(|_| AppLicenseError::Internal)?,
        license_no: row
            .try_get("license_no")
            .map_err(|_| AppLicenseError::Internal)?,
        order_id: row
            .try_get("order_id")
            .map_err(|_| AppLicenseError::Internal)?,
        order_item_id: row
            .try_get("order_item_id")
            .map_err(|_| AppLicenseError::Internal)?,
        buyer_id: row
            .try_get("buyer_id")
            .map_err(|_| AppLicenseError::Internal)?,
        seller_id: row
            .try_get("seller_id")
            .map_err(|_| AppLicenseError::Internal)?,
        listing_id: row
            .try_get("listing_id")
            .map_err(|_| AppLicenseError::Internal)?,
        sales_plan_id: row
            .try_get("sales_plan_id")
            .map_err(|_| AppLicenseError::Internal)?,
        sales_plan_version_id: row
            .try_get("sales_plan_version_id")
            .map_err(|_| AppLicenseError::Internal)?,
        asset_id: row
            .try_get("asset_id")
            .map_err(|_| AppLicenseError::Internal)?,
        asset_version_id: row
            .try_get("asset_version_id")
            .map_err(|_| AppLicenseError::Internal)?,
        status: row
            .try_get("status")
            .map_err(|_| AppLicenseError::Internal)?,
        license_scope: row
            .try_get("license_scope")
            .map_err(|_| AppLicenseError::Internal)?,
        delivery_mode: row
            .try_get("delivery_mode")
            .map_err(|_| AppLicenseError::Internal)?,
        valid_from: row
            .try_get("valid_from")
            .map_err(|_| AppLicenseError::Internal)?,
        valid_until: row
            .try_get("valid_until")
            .map_err(|_| AppLicenseError::Internal)?,
        max_downloads: row
            .try_get("max_downloads")
            .map_err(|_| AppLicenseError::Internal)?,
        max_api_calls: row
            .try_get("max_api_calls")
            .map_err(|_| AppLicenseError::Internal)?,
        api_rate_limit_per_minute: row
            .try_get("api_rate_limit_per_minute")
            .map_err(|_| AppLicenseError::Internal)?,
        created_at: row
            .try_get("created_at")
            .map_err(|_| AppLicenseError::Internal)?,
        updated_at: row
            .try_get("updated_at")
            .map_err(|_| AppLicenseError::Internal)?,
    })
}

fn row_to_grant_summary(row: &sqlx::postgres::PgRow) -> AppLicenseResult<AccessGrantSummary> {
    Ok(AccessGrantSummary {
        id: row.try_get("id").map_err(|_| AppLicenseError::Internal)?,
        grant_no: row
            .try_get("grant_no")
            .map_err(|_| AppLicenseError::Internal)?,
        license_id: row
            .try_get("license_id")
            .map_err(|_| AppLicenseError::Internal)?,
        order_id: row
            .try_get("order_id")
            .map_err(|_| AppLicenseError::Internal)?,
        order_item_id: row
            .try_get("order_item_id")
            .map_err(|_| AppLicenseError::Internal)?,
        buyer_id: row
            .try_get("buyer_id")
            .map_err(|_| AppLicenseError::Internal)?,
        seller_id: row
            .try_get("seller_id")
            .map_err(|_| AppLicenseError::Internal)?,
        asset_id: row
            .try_get("asset_id")
            .map_err(|_| AppLicenseError::Internal)?,
        asset_version_id: row
            .try_get("asset_version_id")
            .map_err(|_| AppLicenseError::Internal)?,
        grant_type: row
            .try_get("grant_type")
            .map_err(|_| AppLicenseError::Internal)?,
        status: row
            .try_get("status")
            .map_err(|_| AppLicenseError::Internal)?,
        valid_from: row
            .try_get("valid_from")
            .map_err(|_| AppLicenseError::Internal)?,
        valid_until: row
            .try_get("valid_until")
            .map_err(|_| AppLicenseError::Internal)?,
        max_downloads: row
            .try_get("max_downloads")
            .map_err(|_| AppLicenseError::Internal)?,
        used_downloads: row
            .try_get("used_downloads")
            .map_err(|_| AppLicenseError::Internal)?,
        max_api_calls: row
            .try_get("max_api_calls")
            .map_err(|_| AppLicenseError::Internal)?,
        used_api_calls: row
            .try_get("used_api_calls")
            .map_err(|_| AppLicenseError::Internal)?,
        api_rate_limit_per_minute: row
            .try_get("api_rate_limit_per_minute")
            .map_err(|_| AppLicenseError::Internal)?,
        created_at: row
            .try_get("created_at")
            .map_err(|_| AppLicenseError::Internal)?,
        updated_at: row
            .try_get("updated_at")
            .map_err(|_| AppLicenseError::Internal)?,
    })
}

fn row_to_token_summary(row: &sqlx::postgres::PgRow) -> AppLicenseResult<LicenseTokenSummary> {
    Ok(LicenseTokenSummary {
        id: row.try_get("id").map_err(|_| AppLicenseError::Internal)?,
        license_id: row
            .try_get("license_id")
            .map_err(|_| AppLicenseError::Internal)?,
        access_grant_id: row
            .try_get("access_grant_id")
            .map_err(|_| AppLicenseError::Internal)?,
        buyer_id: row
            .try_get("buyer_id")
            .map_err(|_| AppLicenseError::Internal)?,
        token_type: row
            .try_get("token_type")
            .map_err(|_| AppLicenseError::Internal)?,
        status: row
            .try_get("status")
            .map_err(|_| AppLicenseError::Internal)?,
        token_prefix: row
            .try_get("token_prefix")
            .map_err(|_| AppLicenseError::Internal)?,
        token_hint: row
            .try_get("token_hint")
            .map_err(|_| AppLicenseError::Internal)?,
        scopes: row
            .try_get("scopes")
            .map_err(|_| AppLicenseError::Internal)?,
        expires_at: row
            .try_get("expires_at")
            .map_err(|_| AppLicenseError::Internal)?,
        last_used_at: row
            .try_get("last_used_at")
            .map_err(|_| AppLicenseError::Internal)?,
        created_at: row
            .try_get("created_at")
            .map_err(|_| AppLicenseError::Internal)?,
        updated_at: row
            .try_get("updated_at")
            .map_err(|_| AppLicenseError::Internal)?,
    })
}

fn row_to_license_event_summary(
    row: &sqlx::postgres::PgRow,
) -> AppLicenseResult<LicenseEventSummary> {
    Ok(LicenseEventSummary {
        id: row.try_get("id").map_err(|_| AppLicenseError::Internal)?,
        license_id: row
            .try_get("license_id")
            .map_err(|_| AppLicenseError::Internal)?,
        access_grant_id: row
            .try_get("access_grant_id")
            .map_err(|_| AppLicenseError::Internal)?,
        license_token_id: row
            .try_get("license_token_id")
            .map_err(|_| AppLicenseError::Internal)?,
        order_id: row
            .try_get("order_id")
            .map_err(|_| AppLicenseError::Internal)?,
        order_item_id: row
            .try_get("order_item_id")
            .map_err(|_| AppLicenseError::Internal)?,
        actor_id: row
            .try_get("actor_id")
            .map_err(|_| AppLicenseError::Internal)?,
        actor_role: row
            .try_get("actor_role")
            .map_err(|_| AppLicenseError::Internal)?,
        event_type: row
            .try_get("event_type")
            .map_err(|_| AppLicenseError::Internal)?,
        from_status: row
            .try_get("from_status")
            .map_err(|_| AppLicenseError::Internal)?,
        to_status: row
            .try_get("to_status")
            .map_err(|_| AppLicenseError::Internal)?,
        comment: row
            .try_get("comment")
            .map_err(|_| AppLicenseError::Internal)?,
        metadata: row
            .try_get("metadata")
            .map_err(|_| AppLicenseError::Internal)?,
        created_at: row
            .try_get("created_at")
            .map_err(|_| AppLicenseError::Internal)?,
    })
}

fn make_token_prefix(prefix: &str, token: &str) -> String {
    let suffix = token
        .chars()
        .skip(prefix.len() + 1)
        .take(4)
        .collect::<String>();
    format!("{prefix}_{suffix}")
}

fn make_token_hint(token: &str) -> Option<String> {
    let tail = token.chars().rev().take(4).collect::<String>();
    let tail = tail.chars().rev().collect::<String>();
    if tail.is_empty() {
        None
    } else {
        Some(format!("****{tail}"))
    }
}
