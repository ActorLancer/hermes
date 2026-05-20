use std::{net::IpAddr, str::FromStr, time::Duration};

use aes_gcm::{Aes256Gcm, KeyInit, Nonce, aead::Aead};
use aws_sdk_s3::{
    Client as S3Client,
    config::{Builder as S3ConfigBuilder, Credentials, Region},
};
use aws_smithy_http_client::{
    Builder as SmithyHttpClientBuilder, Connector as SmithyConnector, proxy::ProxyConfig, tls,
};
use base64ct::{Base64UrlUnpadded, Encoding};
use domain_license::{
    AccessGrantStatus, AccessGrantType, DeliveryMode, LicenseChainStatus, LicenseEventType,
    LicenseStatus, LicenseTokenType, compute_valid_until, ensure_access_grant_transition,
    ensure_license_transition, ensure_non_negative_limits,
};
use hmac::{Hmac, Mac};
use infra_config::{AppConfig, LicenseConfig, S3ProxyMode};
use infra_redis::RedisState;
use ipnet::IpNet;
use jsonschema::JSONSchema;
use rand_core::{OsRng, RngCore};
use reqwest::{
    Method, Url,
    header::{HeaderMap, HeaderName, HeaderValue},
};
use secrecy::{ExposeSecret, SecretString};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::{PgPool, Postgres, Row, Transaction};
use subtle::ConstantTimeEq;
use time::OffsetDateTime;
use tracing::{error, warn};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::{AppLicenseError, AppLicenseResult};

type HmacSha256 = Hmac<Sha256>;
type DownloadRangeResolution = (Option<i64>, Option<i64>, Vec<u8>, u16, Option<String>);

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

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct DownloadEntitlementSummary {
    pub id: Uuid,
    pub grant_id: Uuid,
    pub status: String,
    pub max_downloads: Option<i64>,
    pub used_downloads: i64,
    pub presign_ttl_seconds: i32,
    pub token_ttl_seconds: i32,
    pub allow_range: bool,
    pub force_broker_streaming: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct DownloadTokenIssueResponse {
    pub download_token: String,
    pub expires_at: OffsetDateTime,
    pub download_url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct DownloadAccessLogSummary {
    pub id: Uuid,
    pub session_id: Option<Uuid>,
    pub grant_id: Uuid,
    pub entitlement_id: Uuid,
    pub asset_id: Uuid,
    pub asset_version_id: Option<Uuid>,
    pub request_id: String,
    pub status: String,
    pub http_status: Option<i32>,
    pub bytes_sent: i64,
    pub deny_reason: Option<String>,
    pub failure_code: Option<String>,
    pub failure_message: Option<String>,
    pub created_at: OffsetDateTime,
    pub completed_at: Option<OffsetDateTime>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ApiAccessKeySummary {
    pub id: Uuid,
    pub grant_id: Uuid,
    pub buyer_id: Uuid,
    pub key_prefix: String,
    pub name: String,
    pub status: String,
    pub expires_at: Option<OffsetDateTime>,
    pub last_used_at: Option<OffsetDateTime>,
    pub created_at: OffsetDateTime,
    pub revoked_at: Option<OffsetDateTime>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct CreateApiAccessKeyResponse {
    pub id: Uuid,
    pub name: String,
    pub key: String,
    pub prefix: String,
    pub expires_at: Option<OffsetDateTime>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct AccessCheckInput {
    pub grant_id: Uuid,
    pub action: String,
    pub resource_type: String,
    pub resource_id: Option<Uuid>,
    pub endpoint_id: Option<Uuid>,
    pub requested_units: Option<i64>,
    pub request_ip: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct AccessCheckResult {
    pub allowed: bool,
    pub reason: String,
    pub remaining: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct DownloadDeliveryResult {
    pub request_id: String,
    pub filename: String,
    pub content_type: String,
    pub status_code: u16,
    pub content_range: Option<String>,
    pub bytes: Vec<u8>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct GatewayCallResult {
    pub request_id: String,
    pub status_code: u16,
    pub body: Value,
    pub content_type: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct GatewayInvokeInput {
    pub endpoint_key: String,
    pub method: String,
    pub query: Value,
    pub body: Value,
    pub request_headers: Vec<(String, String)>,
    pub request_ip: Option<String>,
    pub user_agent: Option<String>,
    pub request_id: Option<String>,
    pub idempotency_key: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct CreateApiProviderConnectionInput {
    pub asset_id: Uuid,
    pub provider_mode: String,
    pub name: String,
    pub base_url: Option<String>,
    pub auth_type: Option<String>,
    pub credentials: Option<Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ApiProviderConnectionSummary {
    pub id: Uuid,
    pub seller_id: Uuid,
    pub asset_id: Uuid,
    pub provider_mode: String,
    pub name: String,
    pub base_url: Option<String>,
    pub auth_type: String,
    pub status: String,
    pub health_status: String,
    pub created_at: OffsetDateTime,
    pub updated_at: OffsetDateTime,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct CreateApiEndpointSpecInput {
    pub endpoint_key: String,
    pub title: String,
    pub description: Option<String>,
    pub public_path: String,
    pub upstream_path: Option<String>,
    pub method: String,
    pub request_schema: Value,
    pub response_schema: Value,
    pub hosted_query_template: Option<String>,
    pub hosted_clickhouse_database: Option<String>,
    pub hosted_clickhouse_view: Option<String>,
    pub allowed_headers: Option<Vec<String>>,
    pub blocked_headers: Option<Vec<String>>,
    pub max_rows_default: Option<i32>,
    pub max_response_bytes_default: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ApiEndpointSpecSummary {
    pub id: Uuid,
    pub provider_connection_id: Uuid,
    pub asset_id: Uuid,
    pub seller_id: Uuid,
    pub endpoint_key: String,
    pub title: String,
    pub description: Option<String>,
    pub provider_mode: String,
    pub public_path: String,
    pub upstream_path: Option<String>,
    pub method: String,
    pub max_rows_default: Option<i32>,
    pub max_response_bytes_default: Option<i64>,
    pub status: String,
    pub created_at: OffsetDateTime,
    pub updated_at: OffsetDateTime,
}

#[derive(Debug, Clone)]
struct GatewayEntry {
    grant_id: Uuid,
    entitlement_id: Uuid,
    endpoint_id: Uuid,
    endpoint_key: String,
    provider_mode: String,
    charge_policy: String,
    seller_id: Uuid,
    asset_id: Uuid,
    asset_version_id: Option<Uuid>,
    public_path: String,
    method: String,
    request_schema: Value,
    response_schema: Value,
    hosted_query_template: Option<String>,
    hosted_clickhouse_database: Option<String>,
    hosted_clickhouse_view: Option<String>,
    base_url: Option<String>,
    upstream_path: Option<String>,
    upstream_method: Option<String>,
    allowed_query_params: Option<Vec<String>>,
    allowed_request_headers: Option<Vec<String>>,
    blocked_request_headers: Option<Vec<String>>,
    max_request_bytes: Option<i64>,
    auth_type: String,
    encrypted_credentials: Option<Value>,
    timeout_ms: i32,
    max_calls: Option<i64>,
    used_calls: i64,
    rate_limit_per_minute: Option<i32>,
    rate_limit_per_hour: Option<i32>,
    max_rows_per_call: Option<i32>,
    max_response_bytes: Option<i64>,
    allowed_ip_cidrs: Option<Vec<String>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ApiKeyAuthCacheEntry {
    key_id: Uuid,
    buyer_id: Uuid,
    grant_id: Uuid,
    license_id: Uuid,
    expires_at: Option<OffsetDateTime>,
    license_revocation_version: i64,
    grant_revocation_version: i64,
    api_key_revocation_version: i64,
}

#[derive(Debug, Clone, Copy)]
struct QuotaReservationDecision {
    allowed: bool,
    reserved_in_db: bool,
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
        let service = Self {
            pool,
            redis,
            env: env.into(),
            config,
        };
        if service.config.enabled && service.redis.is_none() {
            warn!(
                "license service running without redis: cache/rate-limit disabled; using postgres advisory lock fallback for issue flow"
            );
        }
        service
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

        if self.redis.is_none() {
            let locked = self
                .try_acquire_issue_advisory_lock_in_tx(&mut tx, evt.order_id)
                .await?;
            if !locked {
                warn!(
                    order_id = %evt.order_id,
                    "skip license issue because postgres advisory lock is held by another worker"
                );
                return Ok(0);
            }
        }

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
            let api_provider_mode = delivery_terms_snapshot
                .get("api_provider_mode")
                .and_then(|v| v.as_str())
                .or_else(|| {
                    delivery_terms_snapshot
                        .get("provider_mode")
                        .and_then(|v| v.as_str())
                })
                .or_else(|| {
                    sales_plan_snapshot
                        .get("terms")
                        .and_then(|v| v.get("api_provider_mode"))
                        .and_then(|v| v.as_str())
                })
                .or_else(|| {
                    sales_plan_snapshot
                        .get("terms")
                        .and_then(|v| v.get("provider_mode"))
                        .and_then(|v| v.as_str())
                })
                .map(|s| s.to_ascii_lowercase());
            if matches!(
                delivery_mode,
                DeliveryMode::Api | DeliveryMode::DownloadAndApi
            ) && api_provider_mode.is_none()
            {
                return Err(AppLicenseError::Unprocessable(
                    "api delivery requires api_provider_mode(hosted/proxy)".to_string(),
                ));
            }

            let license_id = Uuid::now_v7();
            let license_no = generate_license_no();
            let idempotency_key = format!("{}:{}", evt.order_id, order_item_id);
            let chain_status = if self.config.chain.enabled {
                LicenseChainStatus::Pending
            } else {
                LicenseChainStatus::NotRequired
            };
            let order_snapshot = json!({
                "order_id": evt.order_id,
                "order_no": order_no,
                "item_snapshot": item_snapshot,
                "listing_snapshot": listing_snapshot,
                "sales_plan_snapshot": sales_plan_snapshot,
            });

            // TODO(Phase9): when `license.chain.enabled=true`, chain worker should update
            // `licenses.chain_status` through pending -> submitted -> confirmed/failed and
            // fill `chain_license_id`/`chain_tx_hash`. Phase 7 keeps default not_required.
            sqlx::query(
                r#"INSERT INTO licenses (
                    id, license_no, order_id, order_item_id, buyer_id, seller_id,
                    listing_id, sales_plan_id, sales_plan_version_id, asset_id, asset_version_id,
                    status, license_scope, delivery_mode, valid_from, valid_until,
                    max_downloads, max_api_calls, api_rate_limit_per_minute,
                    terms, price_snapshot, license_terms_snapshot, delivery_terms_snapshot, order_snapshot,
                    sales_plan_snapshot, asset_snapshot,
                    source_event_id, idempotency_key, chain_status, issued_at, created_at, updated_at
                ) VALUES (
                    $1,$2,$3,$4,$5,$6,
                    $7,$8,$9,$10,$11,
                    'active',$12,$13,$14,$15,
                    $16,$17,$18,
                    $19,$20,$21,$22,$23,
                    $24,$25,
                    $26,$27,$28::license_chain_status,NOW(),NOW(),NOW()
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
            .bind(sales_plan_snapshot.clone())
            .bind(listing_snapshot.clone())
            .bind(evt.source_event_id)
            .bind(&idempotency_key)
            .bind(chain_status.as_str())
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
                LicenseEventType::LicenseIssued,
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

            let entitlement_terms_snapshot = sales_plan_snapshot
                .get("terms")
                .cloned()
                .unwrap_or_else(|| delivery_terms_snapshot.clone());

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
                        policy, issued_at, created_at, updated_at,
                        listing_id, sales_plan_id, delivery_mode,
                        policy_snapshot, scope_snapshot, quota_snapshot, created_from_event_id, idempotency_key
                    ) VALUES (
                        $1,$2,$3,$4,$5,$6,$7,
                        $8,$9,$10::access_grant_type,'active',
                        $11,$12,$13,0,
                        $14,0,$15,
                        $16,NOW(),NOW(),NOW(),
                        $17,$18,$19,
                        $20,$21,$22,$23,$24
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
                .bind(listing_id)
                .bind(sales_plan_id)
                .bind(match grant_type {
                    AccessGrantType::Download => "file_download",
                    AccessGrantType::Api => {
                        if api_provider_mode.as_deref() == Some("proxy") {
                            "api_proxy"
                        } else {
                            "api_hosted"
                        }
                    }
                })
                .bind(delivery_terms_snapshot.clone())
                .bind(json!({
                    "license_scope": license_scope,
                    "asset_id": asset_id,
                    "asset_version_id": asset_version_id
                }))
                .bind(json!({
                    "max_downloads": grant_max_downloads,
                    "max_api_calls": grant_max_api_calls,
                    "api_rate_limit_per_minute": api_rate_limit_per_minute
                }))
                .bind(evt.source_event_id)
                .bind(format!("grant:{}:{}", license_id, grant_type.as_str()))
                .execute(&mut *tx)
                .await
                .map_err(map_sqlx_error)?;

                self.create_entitlements_for_grant_in_tx(
                    &mut tx,
                    grant_id,
                    buyer_id,
                    seller_id,
                    asset_id,
                    asset_version_id,
                    grant_type,
                    grant_max_downloads.map(i64::from),
                    grant_max_api_calls,
                    api_rate_limit_per_minute,
                    valid_until,
                    api_provider_mode.as_deref(),
                    &entitlement_terms_snapshot,
                )
                .await?;

                self.insert_license_event_in_tx(
                    &mut tx,
                    Some(license_id),
                    Some(grant_id),
                    None,
                    Some(evt.order_id),
                    Some(order_item_id),
                    evt.actor_user_id,
                    Some("worker"),
                    LicenseEventType::AccessGrantCreated,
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

    pub async fn list_access_grants_for_buyer_all(
        &self,
        buyer_id: Uuid,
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
               WHERE buyer_id=$1 AND status=$2::access_grant_status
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
                r#"SELECT id, grant_no, license_id, order_id, order_item_id, buyer_id, seller_id, asset_id,
                      asset_version_id, grant_type::text AS grant_type, status::text AS status,
                      valid_from, valid_until, max_downloads, used_downloads,
                      max_api_calls, used_api_calls, api_rate_limit_per_minute,
                      created_at, updated_at
               FROM access_grants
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
            result.push(row_to_grant_summary(&row)?);
        }
        Ok(result)
    }

    pub async fn get_access_grant_for_buyer(
        &self,
        buyer_id: Uuid,
        grant_id: Uuid,
    ) -> AppLicenseResult<AccessGrantSummary> {
        let row = sqlx::query(
            r#"SELECT id, grant_no, license_id, order_id, order_item_id, buyer_id, seller_id, asset_id,
                      asset_version_id, grant_type::text AS grant_type, status::text AS status,
                      valid_from, valid_until, max_downloads, used_downloads,
                      max_api_calls, used_api_calls, api_rate_limit_per_minute,
                      created_at, updated_at
               FROM access_grants
               WHERE id=$1 AND buyer_id=$2
               LIMIT 1"#,
        )
        .bind(grant_id)
        .bind(buyer_id)
        .fetch_optional(&self.pool)
        .await
        .map_err(|_| AppLicenseError::Internal)?
        .ok_or(AppLicenseError::NotFound)?;
        row_to_grant_summary(&row)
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
            LicenseEventType::LicenseSuspended,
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
            LicenseEventType::LicenseResumed,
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

        let revoked_grants = sqlx::query(
            r#"
            WITH target AS (
                SELECT id, status::text AS from_status
                FROM access_grants
                WHERE license_id=$1 AND status IN ('active','suspended')
                FOR UPDATE
            )
            UPDATE access_grants g
            SET status='revoked', revoked_at=NOW(), revoked_by=$2, revoke_reason=$3, updated_at=NOW()
            FROM target t
            WHERE g.id = t.id
            RETURNING g.id, t.from_status
            "#,
        )
        .bind(license_id)
        .bind(admin_id)
        .bind(reason.as_deref())
        .fetch_all(&mut *tx)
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
            LicenseEventType::LicenseRevoked,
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
                "reason": reason.clone(),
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
            json!({"license_id": license_id, "reason": reason.clone()}),
        )
        .await?;

        for row in revoked_grants {
            let grant_id: Uuid = row.try_get("id").map_err(|_| AppLicenseError::Internal)?;
            let from_status: String = row
                .try_get("from_status")
                .map_err(|_| AppLicenseError::Internal)?;
            self.insert_outbox_in_tx(
                &mut tx,
                "access_grant.revoked.v1",
                "access_grant",
                Some(grant_id),
                Some(admin_id),
                correlation_id.as_deref(),
                request_id.as_deref().and_then(parse_uuid_opt),
                json!({
                    "access_grant_id": grant_id,
                    "license_id": license_id,
                    "buyer_id": buyer_id,
                    "from_status": from_status,
                    "to_status": "revoked",
                    "reason": reason.clone(),
                    "occurred_at": OffsetDateTime::now_utc(),
                }),
            )
            .await?;
        }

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
            LicenseEventType::AccessGrantSuspended,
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
            LicenseEventType::AccessGrantResumed,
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
            LicenseEventType::AccessGrantRevoked,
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
            LicenseEventType::LicenseTokenIssued,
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

            let expired_grants = sqlx::query(
                r#"
                WITH target AS (
                    SELECT id, status::text AS from_status, buyer_id
                    FROM access_grants
                    WHERE license_id=$1 AND status IN ('active','suspended')
                    FOR UPDATE
                )
                UPDATE access_grants g
                SET status='expired', expired_at=NOW(), updated_at=NOW()
                FROM target t
                WHERE g.id = t.id
                RETURNING g.id, t.from_status, t.buyer_id
                "#,
            )
            .bind(license_id)
            .fetch_all(&mut *tx)
            .await
            .map_err(|_| AppLicenseError::Internal)?;

            let expired_tokens = sqlx::query(
                r#"
                UPDATE license_tokens
                SET status='expired', updated_at=NOW()
                WHERE license_id=$1 AND status='active'
                RETURNING id, buyer_id
                "#,
            )
            .bind(license_id)
            .fetch_all(&mut *tx)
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
                LicenseEventType::LicenseExpired,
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

            for row in expired_grants {
                let grant_id: Uuid = row.try_get("id").map_err(|_| AppLicenseError::Internal)?;
                let grant_from_status: String = row
                    .try_get("from_status")
                    .map_err(|_| AppLicenseError::Internal)?;
                let grant_buyer_id: Uuid = row
                    .try_get("buyer_id")
                    .map_err(|_| AppLicenseError::Internal)?;
                self.insert_outbox_in_tx(
                    &mut tx,
                    "access_grant.expired.v1",
                    "access_grant",
                    Some(grant_id),
                    None,
                    None,
                    None,
                    json!({
                        "access_grant_id": grant_id,
                        "license_id": license_id,
                        "buyer_id": grant_buyer_id,
                        "from_status": grant_from_status,
                        "to_status": "expired",
                        "reason": serde_json::Value::Null,
                        "occurred_at": OffsetDateTime::now_utc(),
                    }),
                )
                .await?;
            }

            for row in expired_tokens {
                let token_id: Uuid = row.try_get("id").map_err(|_| AppLicenseError::Internal)?;
                let token_buyer_id: Uuid = row
                    .try_get("buyer_id")
                    .map_err(|_| AppLicenseError::Internal)?;
                self.insert_outbox_in_tx(
                    &mut tx,
                    "license_token.expired.v1",
                    "license_token",
                    Some(token_id),
                    None,
                    None,
                    None,
                    json!({
                        "license_token_id": token_id,
                        "license_id": license_id,
                        "buyer_id": token_buyer_id,
                        "to_status": "expired",
                        "occurred_at": OffsetDateTime::now_utc(),
                    }),
                )
                .await?;
            }

            self.invalidate_for_license(license_id, buyer_id).await;
            self.bump_revocation_version_cache(license_id).await;
        }

        tx.commit().await.map_err(|_| AppLicenseError::Internal)?;
        Ok(rows.len())
    }

    pub async fn process_expired_download_sessions_once(
        &self,
        limit: i64,
        retention_days: i64,
    ) -> AppLicenseResult<usize> {
        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(|_| AppLicenseError::Internal)?;

        let rows = sqlx::query(
            r#"
            SELECT s.id
            FROM delivery_download_sessions s
            WHERE s.status IN ('issued','accepted')
              AND s.expires_at <= NOW()
            ORDER BY s.expires_at ASC
            FOR UPDATE OF s SKIP LOCKED
            LIMIT $1
            "#,
        )
        .bind(limit)
        .fetch_all(&mut *tx)
        .await
        .map_err(|_| AppLicenseError::Internal)?;

        if rows.is_empty() {
            tx.commit().await.map_err(|_| AppLicenseError::Internal)?;
            return Ok(0);
        }

        let processed = rows.len();
        for row in rows {
            let session_id: Uuid = row.try_get("id").map_err(|_| AppLicenseError::Internal)?;
            sqlx::query(
                r#"
                UPDATE delivery_download_sessions
                SET
                  status='expired',
                  finalized_at=COALESCE(finalized_at, NOW()),
                  cleanup_after=COALESCE(cleanup_after, NOW() + ($2::text || ' days')::interval),
                  expire_reason=COALESCE(expire_reason, 'ttl_timeout'),
                  failure_code=COALESCE(failure_code, 'token_expired'),
                  failure_message=COALESCE(failure_message, 'download token expired by maintenance sweep'),
                  updated_at=NOW()
                WHERE id=$1
                "#,
            )
            .bind(session_id)
            .bind(retention_days.to_string())
            .execute(&mut *tx)
            .await
            .map_err(|_| AppLicenseError::Internal)?;

            self.insert_audit_log_in_tx(
                &mut tx,
                None,
                Some("system"),
                "download.session.expired",
                "delivery_download_session",
                Some(session_id),
                None,
                None,
                json!({
                    "session_id": session_id,
                    "reason": "ttl_timeout",
                    "retention_days": retention_days,
                }),
                hash_event("download.session.expired", &[session_id.to_string()]),
            )
            .await?;
        }

        tx.commit().await.map_err(|_| AppLicenseError::Internal)?;
        Ok(processed)
    }

    pub async fn process_download_session_retention_once(
        &self,
        limit: i64,
        retention_days: i64,
        archive_then_delete: bool,
    ) -> AppLicenseResult<usize> {
        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(|_| AppLicenseError::Internal)?;

        // Backfill cleanup_after/finalized_at for terminal rows to ensure deterministic cleanup.
        let _ = sqlx::query(
            r#"
            WITH target AS (
              SELECT id, COALESCE(finalized_at, completed_at, consumed_at, updated_at, NOW()) AS base_ts
              FROM delivery_download_sessions
              WHERE status IN ('completed','failed','expired','revoked','denied')
                AND cleanup_after IS NULL
              ORDER BY created_at ASC
              FOR UPDATE SKIP LOCKED
              LIMIT $1
            )
            UPDATE delivery_download_sessions s
            SET
              finalized_at = COALESCE(s.finalized_at, NOW()),
              cleanup_after = target.base_ts + ($2::text || ' days')::interval,
              updated_at = NOW()
            FROM target
            WHERE s.id = target.id
            "#,
        )
        .bind(limit)
        .bind(retention_days.to_string())
        .execute(&mut *tx)
        .await
        .map_err(|_| AppLicenseError::Internal)?;

        let due_rows = sqlx::query(
            r#"
            SELECT id
            FROM delivery_download_sessions
            WHERE status IN ('completed','failed','expired','revoked','denied')
              AND cleanup_after IS NOT NULL
              AND cleanup_after <= NOW()
            ORDER BY cleanup_after ASC
            FOR UPDATE SKIP LOCKED
            LIMIT $1
            "#,
        )
        .bind(limit)
        .fetch_all(&mut *tx)
        .await
        .map_err(|_| AppLicenseError::Internal)?;

        if due_rows.is_empty() {
            tx.commit().await.map_err(|_| AppLicenseError::Internal)?;
            return Ok(0);
        }

        let mut ids = Vec::with_capacity(due_rows.len());
        for row in due_rows {
            ids.push(
                row.try_get::<Uuid, _>("id")
                    .map_err(|_| AppLicenseError::Internal)?,
            );
        }

        if archive_then_delete {
            sqlx::query(
                r#"
                INSERT INTO delivery_download_sessions_archive
                SELECT s.*, NOW() AS archived_at
                FROM delivery_download_sessions s
                WHERE s.id = ANY($1)
                ON CONFLICT (id) DO UPDATE
                  SET archived_at = EXCLUDED.archived_at
                "#,
            )
            .bind(&ids)
            .execute(&mut *tx)
            .await
            .map_err(|_| AppLicenseError::Internal)?;
        }

        sqlx::query("DELETE FROM delivery_download_sessions WHERE id = ANY($1)")
            .bind(&ids)
            .execute(&mut *tx)
            .await
            .map_err(|_| AppLicenseError::Internal)?;

        for session_id in &ids {
            self.insert_audit_log_in_tx(
                &mut tx,
                None,
                Some("system"),
                "download.session.cleaned",
                "delivery_download_session",
                Some(*session_id),
                None,
                None,
                json!({
                    "session_id": session_id,
                    "archive_then_delete": archive_then_delete,
                    "retention_days": retention_days,
                }),
                hash_event("download.session.cleaned", &[session_id.to_string()]),
            )
            .await?;
        }

        tx.commit().await.map_err(|_| AppLicenseError::Internal)?;
        Ok(ids.len())
    }

    #[allow(clippy::too_many_arguments)]
    async fn transition_license_status(
        &self,
        admin_id: Uuid,
        license_id: Uuid,
        expected_from: &str,
        to_status: &str,
        audit_action: &str,
        event_type: LicenseEventType,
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
                    "UPDATE licenses SET status='active', issued_at=COALESCE(issued_at, NOW()), suspended_at=NULL, suspended_by=NULL, suspend_reason=NULL, updated_at=NOW() WHERE id=$1",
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
        if to_status == "suspended" || to_status == "active" {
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
        event_type: LicenseEventType,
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
        self.bump_grant_revocation_version_cache(grant_id).await;
        self.invalidate_for_license(license_id, buyer_id).await;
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
                    "access:api_key:auth:*",
                    "license:token:introspect:*",
                    "hermes:*:delivery:download_token:*",
                    "hermes:*:delivery:download_token_used:*",
                    "hermes:*:delivery:download_session_lease:*",
                    "hermes:*:gateway:api_key_prefix:*",
                    "hermes:*:gateway:endpoint:*",
                    "hermes:*:quota:api_call:*",
                    "hermes:*:quota:download:*",
                    "hermes:*:rl:api:*",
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

    async fn bump_grant_revocation_version_cache(&self, grant_id: Uuid) {
        if let Some(redis) = &self.redis {
            let _ = redis
                .incr_with_ttl(
                    &self.grant_revocation_version_key(grant_id),
                    Duration::from_secs(60 * 60 * 24 * 30),
                )
                .await;
        }
    }

    async fn bump_api_access_key_revocation_version_cache(&self, key_id: Uuid) {
        if let Some(redis) = &self.redis {
            let _ = redis
                .incr_with_ttl(
                    &self.api_access_key_revocation_version_key(key_id),
                    Duration::from_secs(60 * 60 * 24 * 30),
                )
                .await;
        }
    }

    async fn invalidate_api_key_auth_cache_by_hash(&self, key_hash: &str) {
        if let Some(redis) = &self.redis {
            let _ = redis
                .del(&self.api_key_auth_cache_key_by_hash(key_hash))
                .await;
        }
    }

    async fn read_cache_version(&self, redis: &RedisState, key: &str) -> i64 {
        if let Ok(Some(raw)) = redis.get_string(key).await
            && let Ok(version) = raw.parse::<i64>()
        {
            return version;
        }
        0
    }

    async fn is_api_key_cache_entry_valid(
        &self,
        redis: &RedisState,
        cache: &ApiKeyAuthCacheEntry,
    ) -> bool {
        let now = OffsetDateTime::now_utc();
        if cache.expires_at.is_some_and(|v| now >= v) {
            return false;
        }
        let license_version = self
            .read_cache_version(redis, &self.revocation_version_key(cache.license_id))
            .await;
        if license_version != cache.license_revocation_version {
            return false;
        }
        let grant_version = self
            .read_cache_version(redis, &self.grant_revocation_version_key(cache.grant_id))
            .await;
        if grant_version != cache.grant_revocation_version {
            return false;
        }
        let api_key_version = self
            .read_cache_version(
                redis,
                &self.api_access_key_revocation_version_key(cache.key_id),
            )
            .await;
        api_key_version == cache.api_key_revocation_version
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

    fn grant_revocation_version_key(&self, grant_id: Uuid) -> String {
        format!("access_grant:{grant_id}:revocation_version")
    }

    fn api_access_key_revocation_version_key(&self, key_id: Uuid) -> String {
        format!("api_access_key:{key_id}:revocation_version")
    }

    fn api_key_auth_cache_key_by_hash(&self, key_hash: &str) -> String {
        format!("access:api_key:auth:{key_hash}")
    }

    fn gateway_api_key_prefix_cache_key(&self, prefix: &str) -> String {
        format!("hermes:{}:gateway:api_key_prefix:{prefix}", self.env)
    }

    fn gateway_endpoint_cache_key(&self, endpoint_key: &str, method: &str) -> String {
        format!(
            "hermes:{}:gateway:endpoint:{}:{}",
            self.env,
            endpoint_key,
            method.to_ascii_uppercase()
        )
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
            error!("license token pepper is empty");
            return Err(AppLicenseError::Internal);
        }
        let mut mac = <HmacSha256 as Mac>::new_from_slice(pepper.as_bytes())
            .map_err(|_| AppLicenseError::Internal)?;
        mac.update(raw_token.as_bytes());
        let bytes = mac.finalize().into_bytes();
        Ok(hex::encode(bytes))
    }

    async fn release_issue_lock(&self, key: &str) {
        if let Some(redis) = &self.redis {
            let _ = redis.del(key).await;
        }
    }

    async fn try_acquire_issue_advisory_lock_in_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        order_id: Uuid,
    ) -> AppLicenseResult<bool> {
        let row = sqlx::query("SELECT pg_try_advisory_xact_lock($1) AS locked")
            .bind(Self::issue_advisory_lock_key(order_id))
            .fetch_one(&mut **tx)
            .await
            .map_err(|_| AppLicenseError::Internal)?;
        row.try_get::<bool, _>("locked")
            .map_err(|_| AppLicenseError::Internal)
    }

    fn issue_advisory_lock_key(order_id: Uuid) -> i64 {
        let mut key_bytes = [0_u8; 8];
        key_bytes.copy_from_slice(&order_id.as_bytes()[..8]);
        i64::from_be_bytes(key_bytes)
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
        .map_err(|e| {
            error!(error = ?e, event_type = %event_type, aggregate_type = %aggregate_type, "insert outbox event failed");
            AppLicenseError::Internal
        })?;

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
        .map_err(|e| {
            error!(error = ?e, action = %action, resource_type = %resource_type, "insert audit log failed");
            AppLicenseError::Internal
        })?;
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
        event_type: LicenseEventType,
        from_status: Option<&str>,
        to_status: Option<&str>,
        comment: Option<&str>,
        metadata: serde_json::Value,
        source_event_id: Option<Uuid>,
        request_id: Option<&str>,
        correlation_id: Option<&str>,
    ) -> AppLicenseResult<()> {
        let event_hash = hash_event(
            event_type.as_str(),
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
        .bind(event_type.as_str())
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

    #[allow(clippy::too_many_arguments)]
    async fn create_entitlements_for_grant_in_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        grant_id: Uuid,
        buyer_id: Uuid,
        seller_id: Uuid,
        asset_id: Uuid,
        asset_version_id: Uuid,
        grant_type: AccessGrantType,
        max_downloads: Option<i64>,
        max_api_calls: Option<i64>,
        api_rate_limit_per_minute: Option<i32>,
        valid_until: Option<OffsetDateTime>,
        api_provider_mode: Option<&str>,
        terms_snapshot: &Value,
    ) -> AppLicenseResult<()> {
        sqlx::query(
            r#"INSERT INTO access_grant_scopes (
                 id, grant_id, scope_type, resource_id, resource_ref, allowed_actions, constraints, created_at
               ) VALUES (
                 $1,$2,'asset_version',$3,NULL,$4::text[],$5,NOW()
               )"#,
        )
        .bind(Uuid::now_v7())
        .bind(grant_id)
        .bind(asset_version_id)
        .bind(match grant_type {
            AccessGrantType::Download => vec!["download".to_string()],
            AccessGrantType::Api => vec!["api.call".to_string()],
        })
        .bind(json!({
            "asset_id": asset_id
        }))
        .execute(&mut **tx)
        .await
        .map_err(map_sqlx_error)?;

        match grant_type {
            AccessGrantType::Download => {
                let file = sqlx::query(
                    r#"SELECT id, minio_bucket, minio_object_key, sha256, size_bytes
                       FROM data_asset_files
                       WHERE version_id=$1 AND upload_status='completed'
                       ORDER BY created_at ASC
                       LIMIT 1"#,
                )
                .bind(asset_version_id)
                .fetch_optional(&mut **tx)
                .await
                .map_err(|_| AppLicenseError::Internal)?
                .ok_or_else(|| {
                    AppLicenseError::Unprocessable(
                        "download entitlement requires completed uploaded file".to_string(),
                    )
                })?;

                let file_id: Uuid = file.try_get("id").map_err(|_| AppLicenseError::Internal)?;
                let bucket: String = file
                    .try_get("minio_bucket")
                    .map_err(|_| AppLicenseError::Internal)?;
                let key: String = file
                    .try_get("minio_object_key")
                    .map_err(|_| AppLicenseError::Internal)?;
                let sha256: Option<String> = file
                    .try_get("sha256")
                    .map_err(|_| AppLicenseError::Internal)?;
                let size_bytes: Option<i64> = file
                    .try_get("size_bytes")
                    .map_err(|_| AppLicenseError::Internal)?;

                sqlx::query(
                    r#"INSERT INTO access_grant_quotas (
                         id, grant_id, quota_key, quota_unit, limit_value, used_value, reserved_value,
                         reset_policy, created_at, updated_at
                       ) VALUES (
                         $1,$2,'download_count','download_count',$3,0,0,'none',NOW(),NOW()
                       )
                       ON CONFLICT (grant_id, quota_key) DO NOTHING"#,
                )
                .bind(Uuid::now_v7())
                .bind(grant_id)
                .bind(max_downloads)
                .execute(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;

                let entitlement_id = Uuid::now_v7();
                let presign_ttl_seconds =
                    json_i32_opt(terms_snapshot, &["delivery", "presign_ttl_seconds"])
                        .or_else(|| json_i32_opt(terms_snapshot, &["presign_ttl_seconds"]))
                        .unwrap_or(300)
                        .max(5);
                let token_ttl_seconds =
                    json_i32_opt(terms_snapshot, &["delivery", "token_ttl_seconds"])
                        .or_else(|| json_i32_opt(terms_snapshot, &["token_ttl_seconds"]))
                        .unwrap_or(600)
                        .max(5);
                let allow_range = json_bool_opt(terms_snapshot, &["delivery", "allow_range"])
                    .or_else(|| json_bool_opt(terms_snapshot, &["allow_range"]))
                    .unwrap_or(true);
                let force_broker_streaming =
                    json_bool_opt(terms_snapshot, &["delivery", "force_broker_streaming"])
                        .or_else(|| json_bool_opt(terms_snapshot, &["force_broker_streaming"]))
                        .unwrap_or(true);
                let allowed_ip_cidrs =
                    json_string_array_opt(terms_snapshot, &["delivery", "allowed_ip_cidrs"])
                        .or_else(|| json_string_array_opt(terms_snapshot, &["allowed_ip_cidrs"]));
                sqlx::query(
                    r#"INSERT INTO download_entitlements (
                         id, grant_id, asset_file_id, storage_bucket, storage_object_key, object_hash, object_size_bytes,
                         max_downloads, used_downloads, presign_ttl_seconds, token_ttl_seconds, allow_range,
                         force_broker_streaming, allowed_ip_cidrs, status, created_at, updated_at
                       ) VALUES (
                         $1,$2,$3,$4,$5,$6,$7,
                         $8,0,$9,$10,$11,
                         $12,$13,'active',NOW(),NOW()
                       )"#,
                )
                .bind(entitlement_id)
                .bind(grant_id)
                .bind(file_id)
                .bind(&bucket)
                .bind(&key)
                .bind(sha256)
                .bind(size_bytes)
                .bind(max_downloads)
                .bind(presign_ttl_seconds)
                .bind(token_ttl_seconds)
                .bind(allow_range)
                .bind(force_broker_streaming)
                .bind(allowed_ip_cidrs)
                .execute(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;

                sqlx::query(
                    r#"INSERT INTO access_grant_scopes (
                         id, grant_id, scope_type, resource_id, resource_ref, allowed_actions, constraints, created_at
                       ) VALUES (
                         $1,$2,'file_object',$3,$4,$5::text[],$6,NOW()
                       )"#,
                )
                .bind(Uuid::now_v7())
                .bind(grant_id)
                .bind(file_id)
                .bind(format!("s3://{bucket}/{key}"))
                .bind(vec!["download".to_string()])
                .bind(json!({
                    "max_downloads": max_downloads
                }))
                .execute(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;

                self.insert_outbox_in_tx(
                    tx,
                    "delivery_entitlement.create_requested.v1",
                    "access_grant",
                    Some(grant_id),
                    Some(buyer_id),
                    None,
                    None,
                    json!({
                      "grant_id": grant_id,
                      "entitlement_id": entitlement_id,
                      "entitlement_type": "download"
                    }),
                )
                .await?;
            }
            AccessGrantType::Api => {
                sqlx::query(
                    r#"INSERT INTO access_grant_quotas (
                         id, grant_id, quota_key, quota_unit, limit_value, used_value, reserved_value,
                         reset_policy, created_at, updated_at
                       ) VALUES (
                         $1,$2,'api_call','api_call',$3,0,0,'none',NOW(),NOW()
                       )
                       ON CONFLICT (grant_id, quota_key) DO NOTHING"#,
                )
                .bind(Uuid::now_v7())
                .bind(grant_id)
                .bind(max_api_calls)
                .execute(&mut **tx)
                .await
                .map_err(map_sqlx_error)?;

                let provider_mode = if api_provider_mode == Some("proxy") {
                    "proxy"
                } else {
                    "hosted"
                };
                let endpoint_rows = sqlx::query(
                    r#"SELECT s.id, s.max_rows_default, s.max_response_bytes_default
                       FROM api_endpoint_specs s
                       JOIN api_provider_connections c ON c.id = s.provider_connection_id
                       WHERE s.asset_id=$1
                         AND s.seller_id=$2
                         AND s.status='active'
                         AND c.status='active'
                         AND c.provider_mode=$3
                       ORDER BY s.created_at ASC"#,
                )
                .bind(asset_id)
                .bind(seller_id)
                .bind(provider_mode)
                .fetch_all(&mut **tx)
                .await
                .map_err(|_| AppLicenseError::Internal)?;
                if endpoint_rows.is_empty() {
                    return Err(AppLicenseError::Unprocessable(
                        "api delivery requires active endpoint specs".to_string(),
                    ));
                }
                let rate_limit_per_hour =
                    json_i32_opt(terms_snapshot, &["api_rate_limit_per_hour"])
                        .or_else(|| json_i32_opt(terms_snapshot, &["api", "rate_limit_per_hour"]));
                let timeout_ms = json_i32_opt(terms_snapshot, &["timeout_ms"])
                    .or_else(|| json_i32_opt(terms_snapshot, &["api", "timeout_ms"]))
                    .unwrap_or(10000)
                    .max(1000);
                let charge_policy = json_string_opt(terms_snapshot, &["charge_policy"])
                    .or_else(|| json_string_opt(terms_snapshot, &["api", "charge_policy"]))
                    .filter(|v| {
                        matches!(
                            v.as_str(),
                            "on_request_accepted" | "on_success" | "on_provider_response"
                        )
                    })
                    .unwrap_or_else(|| "on_success".to_string());
                let allowed_ip_cidrs = json_string_array_opt(terms_snapshot, &["allowed_ip_cidrs"])
                    .or_else(|| {
                        json_string_array_opt(terms_snapshot, &["api", "allowed_ip_cidrs"])
                    });
                for endpoint in endpoint_rows {
                    let endpoint_id: Uuid = endpoint
                        .try_get("id")
                        .map_err(|_| AppLicenseError::Internal)?;
                    let max_rows_default: Option<i32> = endpoint
                        .try_get("max_rows_default")
                        .map_err(|_| AppLicenseError::Internal)?;
                    let max_response_bytes_default: Option<i64> = endpoint
                        .try_get("max_response_bytes_default")
                        .map_err(|_| AppLicenseError::Internal)?;
                    let entitlement_id = Uuid::now_v7();
                    sqlx::query(
                        r#"INSERT INTO api_entitlements (
                             id, grant_id, provider_mode, endpoint_id, max_calls, used_calls,
                             rate_limit_per_minute, rate_limit_per_hour, max_rows_per_call, max_response_bytes,
                             timeout_ms, charge_policy, allowed_ip_cidrs, status, created_at, updated_at
                           ) VALUES (
                             $1,$2,$3,$4,$5,0,
                             $6,$7,$8,$9,
                             $10,$11,$12,'active',NOW(),NOW()
                           )"#,
                    )
                    .bind(entitlement_id)
                    .bind(grant_id)
                    .bind(provider_mode)
                    .bind(endpoint_id)
                    .bind(max_api_calls)
                    .bind(api_rate_limit_per_minute)
                    .bind(rate_limit_per_hour)
                    .bind(max_rows_default.unwrap_or(1000))
                    .bind(max_response_bytes_default.unwrap_or(10 * 1024 * 1024))
                    .bind(timeout_ms)
                    .bind(&charge_policy)
                    .bind(allowed_ip_cidrs.clone())
                    .execute(&mut **tx)
                    .await
                    .map_err(map_sqlx_error)?;

                    sqlx::query(
                        r#"INSERT INTO access_grant_scopes (
                             id, grant_id, scope_type, resource_id, resource_ref, allowed_actions, constraints, created_at
                           ) VALUES (
                             $1,$2,'api_endpoint',$3,NULL,$4::text[],$5,NOW()
                           )"#,
                    )
                    .bind(Uuid::now_v7())
                    .bind(grant_id)
                    .bind(endpoint_id)
                    .bind(vec!["api.call".to_string()])
                    .bind(json!({
                      "provider_mode": provider_mode
                    }))
                    .execute(&mut **tx)
                    .await
                    .map_err(map_sqlx_error)?;

                    self.insert_outbox_in_tx(
                        tx,
                        "delivery_entitlement.create_requested.v1",
                        "access_grant",
                        Some(grant_id),
                        Some(buyer_id),
                        None,
                        None,
                        json!({
                          "grant_id": grant_id,
                          "entitlement_id": entitlement_id,
                          "entitlement_type": "api",
                          "endpoint_id": endpoint_id
                        }),
                    )
                    .await?;
                }
            }
        }

        if let Some(until) = valid_until {
            self.insert_outbox_in_tx(
                tx,
                "gateway.route.sync_requested.v1",
                "access_grant",
                Some(grant_id),
                Some(buyer_id),
                None,
                None,
                json!({
                  "grant_id": grant_id,
                  "valid_until": until
                }),
            )
            .await?;
        }
        Ok(())
    }

    pub async fn list_download_entitlements_for_grant(
        &self,
        buyer_id: Uuid,
        grant_id: Uuid,
    ) -> AppLicenseResult<Vec<DownloadEntitlementSummary>> {
        let rows = sqlx::query(
            r#"SELECT e.id, e.grant_id, e.status, e.max_downloads, e.used_downloads,
                      e.presign_ttl_seconds, e.token_ttl_seconds, e.allow_range, e.force_broker_streaming
               FROM download_entitlements e
               JOIN access_grants g ON g.id = e.grant_id
               WHERE e.grant_id = $1 AND g.buyer_id = $2
               ORDER BY e.created_at ASC"#,
        )
        .bind(grant_id)
        .bind(buyer_id)
        .fetch_all(&self.pool)
        .await
        .map_err(|_| AppLicenseError::Internal)?;
        let mut out = Vec::with_capacity(rows.len());
        for row in rows {
            out.push(DownloadEntitlementSummary {
                id: row.try_get("id").map_err(|_| AppLicenseError::Internal)?,
                grant_id: row
                    .try_get("grant_id")
                    .map_err(|_| AppLicenseError::Internal)?,
                status: row
                    .try_get("status")
                    .map_err(|_| AppLicenseError::Internal)?,
                max_downloads: row
                    .try_get("max_downloads")
                    .map_err(|_| AppLicenseError::Internal)?,
                used_downloads: row
                    .try_get("used_downloads")
                    .map_err(|_| AppLicenseError::Internal)?,
                presign_ttl_seconds: row
                    .try_get("presign_ttl_seconds")
                    .map_err(|_| AppLicenseError::Internal)?,
                token_ttl_seconds: row
                    .try_get("token_ttl_seconds")
                    .map_err(|_| AppLicenseError::Internal)?,
                allow_range: row
                    .try_get("allow_range")
                    .map_err(|_| AppLicenseError::Internal)?,
                force_broker_streaming: row
                    .try_get("force_broker_streaming")
                    .map_err(|_| AppLicenseError::Internal)?,
            });
        }
        Ok(out)
    }

    pub async fn list_download_access_logs_for_buyer(
        &self,
        buyer_id: Uuid,
        page: i64,
        page_size: i64,
    ) -> AppLicenseResult<Vec<DownloadAccessLogSummary>> {
        let page = page.max(1);
        let page_size = page_size.clamp(1, 100);
        let offset = (page - 1) * page_size;
        let rows = sqlx::query(
            r#"SELECT
                  id, session_id, grant_id, entitlement_id, asset_id, asset_version_id,
                  request_id, status, http_status, bytes_sent, deny_reason, failure_code, failure_message,
                  created_at, completed_at
               FROM delivery_download_access_logs
               WHERE buyer_id = $1
               ORDER BY created_at DESC
               LIMIT $2 OFFSET $3"#,
        )
        .bind(buyer_id)
        .bind(page_size)
        .bind(offset)
        .fetch_all(&self.pool)
        .await
        .map_err(|_| AppLicenseError::Internal)?;

        let mut out = Vec::with_capacity(rows.len());
        for row in rows {
            out.push(DownloadAccessLogSummary {
                id: row.try_get("id").map_err(|_| AppLicenseError::Internal)?,
                session_id: row
                    .try_get("session_id")
                    .map_err(|_| AppLicenseError::Internal)?,
                grant_id: row
                    .try_get("grant_id")
                    .map_err(|_| AppLicenseError::Internal)?,
                entitlement_id: row
                    .try_get("entitlement_id")
                    .map_err(|_| AppLicenseError::Internal)?,
                asset_id: row
                    .try_get("asset_id")
                    .map_err(|_| AppLicenseError::Internal)?,
                asset_version_id: row
                    .try_get("asset_version_id")
                    .map_err(|_| AppLicenseError::Internal)?,
                request_id: row
                    .try_get("request_id")
                    .map_err(|_| AppLicenseError::Internal)?,
                status: row
                    .try_get("status")
                    .map_err(|_| AppLicenseError::Internal)?,
                http_status: row
                    .try_get("http_status")
                    .map_err(|_| AppLicenseError::Internal)?,
                bytes_sent: row
                    .try_get("bytes_sent")
                    .map_err(|_| AppLicenseError::Internal)?,
                deny_reason: row
                    .try_get("deny_reason")
                    .map_err(|_| AppLicenseError::Internal)?,
                failure_code: row
                    .try_get("failure_code")
                    .map_err(|_| AppLicenseError::Internal)?,
                failure_message: row
                    .try_get("failure_message")
                    .map_err(|_| AppLicenseError::Internal)?,
                created_at: row
                    .try_get("created_at")
                    .map_err(|_| AppLicenseError::Internal)?,
                completed_at: row
                    .try_get("completed_at")
                    .map_err(|_| AppLicenseError::Internal)?,
            });
        }
        Ok(out)
    }

    pub async fn issue_download_token(
        &self,
        buyer_id: Uuid,
        grant_id: Uuid,
        entitlement_id: Uuid,
        request_ip: Option<String>,
        user_agent: Option<String>,
        idempotency_key: Option<String>,
    ) -> AppLicenseResult<DownloadTokenIssueResponse> {
        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(|_| AppLicenseError::Internal)?;

        let row = sqlx::query(
            r#"SELECT
                  g.id AS grant_id,
                  g.buyer_id,
                  g.seller_id,
                  g.asset_id,
                  g.asset_version_id,
                  g.status::text AS grant_status,
                  g.valid_from AS grant_valid_from,
                  g.valid_until AS grant_valid_until,
                  l.id AS license_id,
                  l.status::text AS license_status,
                  l.valid_from AS license_valid_from,
                  l.valid_until AS license_valid_until,
                  e.id AS entitlement_id,
                  e.asset_file_id,
                  e.storage_bucket,
                  e.storage_object_key,
                  e.object_hash,
                  e.object_size_bytes,
                  e.status AS entitlement_status,
                  e.token_ttl_seconds,
                  e.allowed_ip_cidrs,
                  e.allow_range,
                  e.force_broker_streaming
               FROM access_grants g
               JOIN licenses l ON l.id = g.license_id
               JOIN download_entitlements e ON e.grant_id = g.id
               WHERE g.id = $1 AND e.id = $2
               FOR UPDATE"#,
        )
        .bind(grant_id)
        .bind(entitlement_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|_| AppLicenseError::Internal)?
        .ok_or(AppLicenseError::NotFound)?;

        let grant_owner: Uuid = row
            .try_get("buyer_id")
            .map_err(|_| AppLicenseError::Internal)?;
        if grant_owner != buyer_id {
            return Err(AppLicenseError::Forbidden);
        }
        let grant_status: String = row
            .try_get("grant_status")
            .map_err(|_| AppLicenseError::Internal)?;
        let license_status: String = row
            .try_get("license_status")
            .map_err(|_| AppLicenseError::Internal)?;
        let entitlement_status: String = row
            .try_get("entitlement_status")
            .map_err(|_| AppLicenseError::Internal)?;
        if grant_status != "active" || license_status != "active" || entitlement_status != "active"
        {
            return Err(AppLicenseError::Unprocessable(
                "grant/license/entitlement not active".to_string(),
            ));
        }

        let now = OffsetDateTime::now_utc();
        let grant_valid_from: OffsetDateTime = row
            .try_get("grant_valid_from")
            .map_err(|_| AppLicenseError::Internal)?;
        let grant_valid_until: Option<OffsetDateTime> = row
            .try_get("grant_valid_until")
            .map_err(|_| AppLicenseError::Internal)?;
        let license_valid_from: OffsetDateTime = row
            .try_get("license_valid_from")
            .map_err(|_| AppLicenseError::Internal)?;
        let license_valid_until: Option<OffsetDateTime> = row
            .try_get("license_valid_until")
            .map_err(|_| AppLicenseError::Internal)?;
        if now < grant_valid_from || now < license_valid_from {
            return Err(AppLicenseError::Unprocessable(
                "grant not started".to_string(),
            ));
        }
        if grant_valid_until.is_some_and(|v| now >= v)
            || license_valid_until.is_some_and(|v| now >= v)
        {
            return Err(AppLicenseError::Unprocessable("grant expired".to_string()));
        }

        let allowed_ip_cidrs: Option<Vec<String>> = row
            .try_get("allowed_ip_cidrs")
            .map_err(|_| AppLicenseError::Internal)?;
        if let Some(c) = &allowed_ip_cidrs
            && !c.is_empty()
            && !ip_allowed(request_ip.as_deref(), c)
        {
            return Err(AppLicenseError::Forbidden);
        }

        let idempotency_key = idempotency_key
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        if let Some(ref key) = idempotency_key {
            let existing = sqlx::query(
                r#"SELECT id
                   FROM delivery_download_sessions
                   WHERE buyer_id=$1
                     AND grant_id=$2
                     AND entitlement_id=$3
                     AND idempotency_key=$4
                   LIMIT 1
                   FOR UPDATE"#,
            )
            .bind(buyer_id)
            .bind(grant_id)
            .bind(entitlement_id)
            .bind(key)
            .fetch_optional(&mut *tx)
            .await
            .map_err(|_| AppLicenseError::Internal)?;
            if existing.is_some() {
                return Err(AppLicenseError::Conflict(
                    "idempotency key already used for download token issuance".to_string(),
                ));
            }
        }

        let token_ttl_seconds: i32 = row
            .try_get("token_ttl_seconds")
            .map_err(|_| AppLicenseError::Internal)?;
        let raw = self.generate_download_token();
        let token_hash = self.hash_token(&raw).map_err(|e| {
            error!(error = ?e, "hash download token failed");
            e
        })?;
        let expires_at = now + time::Duration::seconds(i64::from(token_ttl_seconds.max(5)));
        let token_id = Uuid::now_v7();
        let token_prefix = raw.chars().take(18).collect::<String>();
        let seller_id: Uuid = row
            .try_get("seller_id")
            .map_err(|_| AppLicenseError::Internal)?;
        let asset_id: Uuid = row
            .try_get("asset_id")
            .map_err(|_| AppLicenseError::Internal)?;
        let asset_version_id: Uuid = row
            .try_get("asset_version_id")
            .map_err(|_| AppLicenseError::Internal)?;
        let asset_file_id: Option<Uuid> = row
            .try_get("asset_file_id")
            .map_err(|_| AppLicenseError::Internal)?;
        let storage_bucket: String = row
            .try_get("storage_bucket")
            .map_err(|_| AppLicenseError::Internal)?;
        let storage_object_key: String = row
            .try_get("storage_object_key")
            .map_err(|_| AppLicenseError::Internal)?;
        let object_hash: Option<String> = row
            .try_get("object_hash")
            .map_err(|_| AppLicenseError::Internal)?;
        let object_size_bytes: Option<i64> = row
            .try_get("object_size_bytes")
            .map_err(|_| AppLicenseError::Internal)?;
        let allow_range: bool = row
            .try_get("allow_range")
            .map_err(|_| AppLicenseError::Internal)?;
        let force_broker_streaming: bool = row
            .try_get("force_broker_streaming")
            .map_err(|_| AppLicenseError::Internal)?;
        let bind_ip = allowed_ip_cidrs.as_ref().is_some_and(|v| !v.is_empty());

        sqlx::query(
            r#"INSERT INTO delivery_download_sessions (
                  id, entitlement_id, grant_id, buyer_id, seller_id, asset_id, asset_version_id, asset_file_id,
                  storage_bucket, storage_object_key, object_hash, object_size_bytes,
                  token_prefix, token_hash, status, request_ip, user_agent, bind_ip,
                  allow_range, force_broker_streaming, expires_at, idempotency_key, created_at, updated_at
               ) VALUES (
                  $1,$2,$3,$4,$5,$6,$7,$8,
                  $9,$10,$11,$12,
                  $13,$14,'issued',$15::inet,$16,$17,
                  $18,$19,$20,$21,NOW(),NOW()
               )"#,
        )
        .bind(token_id)
        .bind(entitlement_id)
        .bind(grant_id)
        .bind(buyer_id)
        .bind(seller_id)
        .bind(asset_id)
        .bind(asset_version_id)
        .bind(asset_file_id)
        .bind(&storage_bucket)
        .bind(&storage_object_key)
        .bind(object_hash.as_deref())
        .bind(object_size_bytes)
        .bind(&token_prefix)
        .bind(&token_hash)
        .bind(request_ip.as_deref())
        .bind(user_agent.as_deref())
        .bind(bind_ip)
        .bind(allow_range)
        .bind(force_broker_streaming)
        .bind(expires_at)
        .bind(
            idempotency_key
                .clone()
                .unwrap_or_else(|| format!("download-token:{token_id}")),
        )
        .execute(&mut *tx)
        .await
        .map_err(|e| {
            error!(error = ?e, "insert download token failed");
            map_sqlx_error(e)
        })?;

        self.insert_audit_log_in_tx(
            &mut tx,
            Some(buyer_id),
            Some("buyer"),
            "download.token.issued",
            "download_token",
            Some(token_id),
            None,
            None,
            json!({
                "grant_id": grant_id,
                "entitlement_id": entitlement_id
            }),
            hash_event("download.token.issued", &[token_id.to_string()]),
        )
        .await?;
        self.insert_outbox_in_tx(
            &mut tx,
            "download.token.issued.v1",
            "download_token",
            Some(token_id),
            Some(buyer_id),
            None,
            None,
            json!({
                "download_token_id": token_id,
                "grant_id": grant_id,
                "entitlement_id": entitlement_id,
                "buyer_id": buyer_id,
                "expires_at": expires_at
            }),
        )
        .await?;
        tx.commit().await.map_err(|_| AppLicenseError::Internal)?;

        if let Some(redis) = &self.redis {
            let cache_key = format!("hermes:{}:delivery:download_token:{token_hash}", self.env);
            let cache_payload = json!({
                "session_id": token_id,
                "grant_id": grant_id,
                "entitlement_id": entitlement_id,
                "buyer_id": buyer_id,
                "asset_id": asset_id,
                "expires_at": expires_at,
                "bind_ip": bind_ip,
                "request_ip": request_ip,
                "status": "issued"
            });
            let _ = redis
                .set_json_ex(
                    &cache_key,
                    &cache_payload,
                    Duration::from_secs(u64::try_from(token_ttl_seconds.max(5)).unwrap_or(600)),
                )
                .await;
        }

        Ok(DownloadTokenIssueResponse {
            download_token: raw.clone(),
            expires_at,
            download_url: format!("/api/v1/delivery/downloads/{raw}"),
        })
    }

    pub async fn consume_download_token(
        &self,
        raw_token: &str,
        request_id: String,
        request_ip: Option<String>,
        user_agent: Option<String>,
        range_header: Option<String>,
    ) -> AppLicenseResult<DownloadDeliveryResult> {
        let token_hash = self.hash_token(raw_token).map_err(|e| {
            error!(error = ?e, "hash download token for consume failed");
            e
        })?;
        if let Some(redis) = &self.redis {
            let replay_key = format!(
                "hermes:{}:delivery:download_token_used:{token_hash}",
                self.env
            );
            match redis
                .set_nx_ex(&replay_key, &request_id, Duration::from_secs(24 * 60 * 60))
                .await
            {
                Ok(first_use) => {
                    if !first_use {
                        return Err(AppLicenseError::Conflict(
                            "download token replay detected".to_string(),
                        ));
                    }
                }
                Err(err) => {
                    warn!(error = ?err, "download replay guard redis unavailable; fallback to postgres");
                }
            }
        }

        let mut tx = self.pool.begin().await.map_err(|e| {
            error!(error = ?e, "begin consume_download_token transaction failed");
            AppLicenseError::Internal
        })?;

        let row = sqlx::query(
            r#"SELECT
                  t.id AS token_id,
                  t.entitlement_id,
                  t.grant_id,
                  t.buyer_id,
                  t.status AS token_status,
                  t.expires_at,
                  t.allow_range,
                  COALESCE(t.storage_bucket, e.storage_bucket) AS storage_bucket,
                  COALESCE(t.storage_object_key, e.storage_object_key) AS storage_object_key,
                  e.max_downloads,
                  e.used_downloads,
                  e.allowed_ip_cidrs,
                  e.status AS entitlement_status,
                  g.asset_id,
                  g.asset_version_id,
                  g.seller_id,
                  g.status::text AS grant_status,
                  l.id AS license_id,
                  l.status::text AS license_status
               FROM delivery_download_sessions t
               JOIN download_entitlements e ON e.id = t.entitlement_id
               JOIN access_grants g ON g.id = t.grant_id
               JOIN licenses l ON l.id = g.license_id
               WHERE t.token_hash = $1
               LIMIT 1
               FOR UPDATE"#,
        )
        .bind(token_hash)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|e| {
            error!(error = ?e, "load download session failed");
            AppLicenseError::Internal
        })?
        .ok_or(AppLicenseError::Unauthorized)?;

        let token_id: Uuid = row.try_get("token_id").map_err(|e| {
            error!(error = ?e, "decode token_id failed");
            AppLicenseError::Internal
        })?;
        let grant_id: Uuid = row.try_get("grant_id").map_err(|e| {
            error!(error = ?e, "decode grant_id failed");
            AppLicenseError::Internal
        })?;
        let entitlement_id: Uuid = row.try_get("entitlement_id").map_err(|e| {
            error!(error = ?e, "decode entitlement_id failed");
            AppLicenseError::Internal
        })?;
        if let Some(redis) = &self.redis {
            let lease_key = format!(
                "hermes:{}:delivery:download_session_lease:{}",
                self.env, token_id
            );
            match redis
                .set_nx_ex(&lease_key, &request_id, Duration::from_secs(900))
                .await
            {
                Ok(leased) => {
                    if !leased {
                        return Err(AppLicenseError::Conflict(
                            "download session is already in progress".to_string(),
                        ));
                    }
                }
                Err(err) => {
                    warn!(error = ?err, "download lease guard redis unavailable; fallback to postgres");
                }
            }
        }
        let buyer_id: Uuid = row.try_get("buyer_id").map_err(|e| {
            error!(error = ?e, "decode buyer_id failed");
            AppLicenseError::Internal
        })?;
        let expires_at: OffsetDateTime = row.try_get("expires_at").map_err(|e| {
            error!(error = ?e, "decode expires_at failed");
            AppLicenseError::Internal
        })?;
        let token_status: String = row.try_get("token_status").map_err(|e| {
            error!(error = ?e, "decode token_status failed");
            AppLicenseError::Internal
        })?;
        let entitlement_status: String = row.try_get("entitlement_status").map_err(|e| {
            error!(error = ?e, "decode entitlement_status failed");
            AppLicenseError::Internal
        })?;
        let grant_status: String = row.try_get("grant_status").map_err(|e| {
            error!(error = ?e, "decode grant_status failed");
            AppLicenseError::Internal
        })?;
        let license_status: String = row.try_get("license_status").map_err(|e| {
            error!(error = ?e, "decode license_status failed");
            AppLicenseError::Internal
        })?;
        let seller_id: Uuid = row.try_get("seller_id").map_err(|e| {
            error!(error = ?e, "decode seller_id failed");
            AppLicenseError::Internal
        })?;
        let asset_id: Uuid = row.try_get("asset_id").map_err(|e| {
            error!(error = ?e, "decode asset_id failed");
            AppLicenseError::Internal
        })?;
        let asset_version_id: Uuid = row.try_get("asset_version_id").map_err(|e| {
            error!(error = ?e, "decode asset_version_id failed");
            AppLicenseError::Internal
        })?;
        let request_causation = parse_uuid_opt(&request_id);
        if !matches!(token_status.as_str(), "issued" | "accepted")
            || entitlement_status != "active"
            || grant_status != "active"
            || license_status != "active"
        {
            sqlx::query(
                "UPDATE delivery_download_sessions SET status='failed', failure_code='status_invalid', failure_message='token/grant/license/entitlement invalid', updated_at=NOW() WHERE id=$1",
            )
            .bind(token_id)
            .execute(&mut *tx)
            .await
            .map_err(|_| AppLicenseError::Internal)?;
            sqlx::query(
                r#"INSERT INTO delivery_download_access_logs (
                     id, session_id, grant_id, entitlement_id, token_id, buyer_id, seller_id,
                     asset_id, asset_version_id, request_id, request_ip, user_agent, method, path,
                     status, http_status, bytes_sent, deny_reason, failure_code, failure_message,
                     started_at, completed_at, latency_ms, created_at
                   ) VALUES (
                     $1,$2,$3,$4,$5,$6,$7,
                     $8,$9,$10,$11::inet,$12,'GET','/api/v1/delivery/downloads/{token}',
                     'denied',401,0,'status_invalid','status_invalid','token/grant/license/entitlement invalid',
                     NOW(),NOW(),0,NOW()
                   )"#,
            )
            .bind(Uuid::now_v7())
            .bind(token_id)
            .bind(grant_id)
            .bind(entitlement_id)
            .bind(token_id)
            .bind(buyer_id)
            .bind(seller_id)
            .bind(asset_id)
            .bind(asset_version_id)
            .bind(&request_id)
            .bind(request_ip.as_deref())
            .bind(user_agent.as_deref())
            .execute(&mut *tx)
            .await
            .map_err(|_| AppLicenseError::Internal)?;
            self.insert_outbox_in_tx(
                &mut tx,
                "download.denied.v1",
                "download_session",
                Some(token_id),
                Some(buyer_id),
                Some(request_id.as_str()),
                request_causation,
                json!({
                    "download_session_id": token_id,
                    "grant_id": grant_id,
                    "entitlement_id": entitlement_id,
                    "request_id": request_id,
                    "deny_reason": "status_invalid"
                }),
            )
            .await?;
            tx.commit().await.map_err(|_| AppLicenseError::Internal)?;
            return Err(AppLicenseError::Unauthorized);
        }
        if OffsetDateTime::now_utc() >= expires_at {
            sqlx::query(
                "UPDATE delivery_download_sessions SET status='failed', failure_code='token_expired', failure_message='download token expired', updated_at=NOW() WHERE id=$1",
            )
            .bind(token_id)
            .execute(&mut *tx)
            .await
            .map_err(|e| {
                error!(error = ?e, "update delivery_download_sessions for token_expired failed");
                AppLicenseError::Internal
            })?;
            sqlx::query(
                r#"INSERT INTO delivery_download_access_logs (
                     id, session_id, grant_id, entitlement_id, token_id, buyer_id, seller_id,
                     asset_id, asset_version_id, request_id, request_ip, user_agent, method, path,
                     status, http_status, bytes_sent, deny_reason, failure_code, failure_message,
                     started_at, completed_at, latency_ms, created_at
                   ) VALUES (
                     $1,$2,$3,$4,$5,$6,$7,
                     $8,$9,$10,$11::inet,$12,'GET','/api/v1/delivery/downloads/{token}',
                     'denied',401,0,'token_expired','token_expired','download token expired',
                     NOW(),NOW(),0,NOW()
                   )"#,
            )
            .bind(Uuid::now_v7())
            .bind(token_id)
            .bind(grant_id)
            .bind(entitlement_id)
            .bind(token_id)
            .bind(buyer_id)
            .bind(seller_id)
            .bind(asset_id)
            .bind(asset_version_id)
            .bind(&request_id)
            .bind(request_ip.as_deref())
            .bind(user_agent.as_deref())
            .execute(&mut *tx)
            .await
            .map_err(|e| {
                error!(error = ?e, "insert delivery_download_access_logs for token_expired failed");
                AppLicenseError::Internal
            })?;
            self.insert_outbox_in_tx(
                &mut tx,
                "download.denied.v1",
                "download_session",
                Some(token_id),
                Some(buyer_id),
                Some(request_id.as_str()),
                request_causation,
                json!({
                    "download_session_id": token_id,
                    "grant_id": grant_id,
                    "entitlement_id": entitlement_id,
                    "request_id": request_id,
                    "deny_reason": "token_expired"
                }),
            )
            .await?;
            tx.commit().await.map_err(|e| {
                error!(error = ?e, "commit token_expired denial failed");
                AppLicenseError::Internal
            })?;
            return Err(AppLicenseError::Unauthorized);
        }
        let allowed_ip_cidrs: Option<Vec<String>> =
            row.try_get("allowed_ip_cidrs").map_err(|e| {
                error!(error = ?e, "decode allowed_ip_cidrs failed");
                AppLicenseError::Internal
            })?;
        if let Some(c) = &allowed_ip_cidrs
            && !c.is_empty()
            && !ip_allowed(request_ip.as_deref(), c)
        {
            sqlx::query(
                "UPDATE delivery_download_sessions SET status='failed', failure_code='ip_not_allowed', failure_message='request ip is not allowed', updated_at=NOW() WHERE id=$1",
            )
            .bind(token_id)
            .execute(&mut *tx)
            .await
            .map_err(|_| AppLicenseError::Internal)?;
            sqlx::query(
                r#"INSERT INTO delivery_download_access_logs (
                     id, session_id, grant_id, entitlement_id, token_id, buyer_id, seller_id,
                     asset_id, asset_version_id, request_id, request_ip, user_agent, method, path,
                     status, http_status, bytes_sent, deny_reason, failure_code, failure_message,
                     started_at, completed_at, latency_ms, created_at
                   ) VALUES (
                     $1,$2,$3,$4,$5,$6,$7,
                     $8,$9,$10,$11::inet,$12,'GET','/api/v1/delivery/downloads/{token}',
                     'denied',403,0,'ip_not_allowed','ip_not_allowed','request ip is not allowed',
                     NOW(),NOW(),0,NOW()
                   )"#,
            )
            .bind(Uuid::now_v7())
            .bind(token_id)
            .bind(grant_id)
            .bind(entitlement_id)
            .bind(token_id)
            .bind(buyer_id)
            .bind(seller_id)
            .bind(asset_id)
            .bind(asset_version_id)
            .bind(&request_id)
            .bind(request_ip.as_deref())
            .bind(user_agent.as_deref())
            .execute(&mut *tx)
            .await
            .map_err(|_| AppLicenseError::Internal)?;
            self.insert_outbox_in_tx(
                &mut tx,
                "download.denied.v1",
                "download_session",
                Some(token_id),
                Some(buyer_id),
                Some(request_id.as_str()),
                request_causation,
                json!({
                    "download_session_id": token_id,
                    "grant_id": grant_id,
                    "entitlement_id": entitlement_id,
                    "request_id": request_id,
                    "deny_reason": "ip_not_allowed"
                }),
            )
            .await?;
            tx.commit().await.map_err(|_| AppLicenseError::Internal)?;
            return Err(AppLicenseError::Forbidden);
        }

        let max_downloads: Option<i64> = row.try_get("max_downloads").map_err(|e| {
            error!(error = ?e, "decode max_downloads failed");
            AppLicenseError::Internal
        })?;
        let used_downloads: i64 = row.try_get("used_downloads").map_err(|e| {
            error!(error = ?e, "decode used_downloads failed");
            AppLicenseError::Internal
        })?;
        let quota_decision = self
            .consume_download_quota_atomic(grant_id, entitlement_id, max_downloads, used_downloads)
            .await
            .map_err(|e| {
                error!(error = ?e, "consume_download_quota_atomic failed");
                e
            })?;
        if !quota_decision.allowed {
            sqlx::query(
                "UPDATE delivery_download_sessions SET status='failed', failure_code='quota_exhausted', failure_message='download quota exhausted', updated_at=NOW() WHERE id=$1",
            )
            .bind(token_id)
            .execute(&mut *tx)
            .await
            .map_err(|_| AppLicenseError::Internal)?;
            sqlx::query(
                r#"INSERT INTO delivery_download_access_logs (
                     id, session_id, grant_id, entitlement_id, token_id, buyer_id, seller_id,
                     asset_id, asset_version_id, request_id, request_ip, user_agent, method, path,
                     status, http_status, bytes_sent, deny_reason, failure_code, failure_message,
                     started_at, completed_at, latency_ms, created_at
                   ) VALUES (
                     $1,$2,$3,$4,$5,$6,$7,
                     $8,$9,$10,$11::inet,$12,'GET','/api/v1/delivery/downloads/{token}',
                     'denied',429,0,'quota_exhausted','quota_exhausted','download quota exhausted',
                     NOW(),NOW(),0,NOW()
                   )"#,
            )
            .bind(Uuid::now_v7())
            .bind(token_id)
            .bind(grant_id)
            .bind(entitlement_id)
            .bind(token_id)
            .bind(buyer_id)
            .bind(seller_id)
            .bind(asset_id)
            .bind(asset_version_id)
            .bind(&request_id)
            .bind(request_ip.as_deref())
            .bind(user_agent.as_deref())
            .execute(&mut *tx)
            .await
            .map_err(|_| AppLicenseError::Internal)?;
            self.insert_outbox_in_tx(
                &mut tx,
                "quota.exhausted.v1",
                "download_entitlement",
                Some(entitlement_id),
                Some(buyer_id),
                Some(request_id.as_str()),
                request_causation,
                json!({
                    "download_session_id": token_id,
                    "grant_id": grant_id,
                    "entitlement_id": entitlement_id,
                    "request_id": request_id
                }),
            )
            .await?;
            self.insert_outbox_in_tx(
                &mut tx,
                "download.denied.v1",
                "download_session",
                Some(token_id),
                Some(buyer_id),
                Some(request_id.as_str()),
                request_causation,
                json!({
                    "download_session_id": token_id,
                    "grant_id": grant_id,
                    "entitlement_id": entitlement_id,
                    "request_id": request_id,
                    "deny_reason": "quota_exhausted"
                }),
            )
            .await?;
            tx.commit().await.map_err(|_| AppLicenseError::Internal)?;
            return Err(AppLicenseError::Unprocessable(
                "download quota exhausted".to_string(),
            ));
        }

        let reservation_id = Uuid::now_v7();
        sqlx::query(
            r#"INSERT INTO quota_reservations (
                 id, grant_id, entitlement_type, entitlement_id, quota_key, units, status,
                 reason, request_id, reserved_at, expires_at, created_at, updated_at
               ) VALUES (
                 $1, $2, 'download', $3, 'download_count', 1, 'reserved',
                 $5, $4, NOW(), NOW() + INTERVAL '5 minutes', NOW(), NOW()
               )"#,
        )
        .bind(reservation_id)
        .bind(grant_id)
        .bind(entitlement_id)
        .bind(format!("download:{request_id}"))
        .bind(if quota_decision.reserved_in_db {
            Some("postgres_fallback")
        } else {
            None
        })
        .execute(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        self.insert_outbox_in_tx(
            &mut tx,
            "quota.reserved.v1",
            "quota_reservation",
            Some(reservation_id),
            Some(buyer_id),
            Some(request_id.as_str()),
            request_causation,
            json!({
                "quota_reservation_id": reservation_id,
                "download_session_id": token_id,
                "grant_id": grant_id,
                "entitlement_id": entitlement_id,
                "quota_key": "download_count",
                "units": 1
            }),
        )
        .await?;

        sqlx::query(
            "UPDATE delivery_download_sessions SET status='accepted', accepted_at=NOW(), request_id=$2, updated_at=NOW() WHERE id=$1",
        )
        .bind(token_id)
        .bind(&request_id)
        .execute(&mut *tx)
        .await
        .map_err(|_| AppLicenseError::Internal)?;
        self.insert_outbox_in_tx(
            &mut tx,
            "download.session.accepted.v1",
            "download_session",
            Some(token_id),
            Some(buyer_id),
            None,
            Some(request_id.as_str()).and_then(parse_uuid_opt),
            json!({
                "download_session_id": token_id,
                "grant_id": grant_id,
                "entitlement_id": entitlement_id,
                "request_id": request_id
            }),
        )
        .await?;

        let updated = sqlx::query(
            "UPDATE delivery_download_sessions SET status='consumed', consumed_at=NOW(), started_at=COALESCE(started_at, NOW()), updated_at=NOW() WHERE id=$1 AND status IN ('issued','accepted') AND consumed_at IS NULL RETURNING id",
        )
        .bind(token_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|_| AppLicenseError::Internal)?;
        if updated.is_none() {
            sqlx::query(
                "UPDATE delivery_download_sessions SET status='failed', failure_code='already_consumed', failure_message='download token already consumed', updated_at=NOW() WHERE id=$1",
            )
            .bind(token_id)
            .execute(&mut *tx)
            .await
            .map_err(|_| AppLicenseError::Internal)?;
            sqlx::query(
                r#"INSERT INTO delivery_download_access_logs (
                     id, session_id, grant_id, entitlement_id, token_id, buyer_id, seller_id,
                     asset_id, asset_version_id, request_id, request_ip, user_agent, method, path,
                     status, http_status, bytes_sent, deny_reason, failure_code, failure_message,
                     started_at, completed_at, latency_ms, created_at
                   ) VALUES (
                     $1,$2,$3,$4,$5,$6,$7,
                     $8,$9,$10,$11::inet,$12,'GET','/api/v1/delivery/downloads/{token}',
                     'denied',401,0,'already_consumed','already_consumed','download token already consumed',
                     NOW(),NOW(),0,NOW()
                   )"#,
            )
            .bind(Uuid::now_v7())
            .bind(token_id)
            .bind(grant_id)
            .bind(entitlement_id)
            .bind(token_id)
            .bind(buyer_id)
            .bind(seller_id)
            .bind(asset_id)
            .bind(asset_version_id)
            .bind(&request_id)
            .bind(request_ip.as_deref())
            .bind(user_agent.as_deref())
            .execute(&mut *tx)
            .await
            .map_err(|_| AppLicenseError::Internal)?;
            self.insert_outbox_in_tx(
                &mut tx,
                "download.denied.v1",
                "download_session",
                Some(token_id),
                Some(buyer_id),
                Some(request_id.as_str()),
                request_causation,
                json!({
                    "download_session_id": token_id,
                    "grant_id": grant_id,
                    "entitlement_id": entitlement_id,
                    "request_id": request_id,
                    "deny_reason": "already_consumed"
                }),
            )
            .await?;
            tx.commit().await.map_err(|_| AppLicenseError::Internal)?;
            return Err(AppLicenseError::Unauthorized);
        }
        self.insert_outbox_in_tx(
            &mut tx,
            "download.started.v1",
            "download_session",
            Some(token_id),
            Some(buyer_id),
            None,
            Some(request_id.as_str()).and_then(parse_uuid_opt),
            json!({
                "download_session_id": token_id,
                "grant_id": grant_id,
                "entitlement_id": entitlement_id,
                "request_id": request_id
            }),
        )
        .await?;

        let bucket: String = row.try_get("storage_bucket").map_err(|e| {
            error!(error = ?e, "decode download storage_bucket failed");
            AppLicenseError::Internal
        })?;
        let key: String = row.try_get("storage_object_key").map_err(|e| {
            error!(error = ?e, "decode download storage_object_key failed");
            AppLicenseError::Internal
        })?;
        let allow_range: bool = row
            .try_get("allow_range")
            .map_err(|_| AppLicenseError::Internal)?;
        let (content_type, bytes) = match fetch_object_bytes(&bucket, &key).await {
            Ok(v) => v,
            Err(err) => {
                self.release_download_quota_atomic(
                    grant_id,
                    entitlement_id,
                    quota_decision.reserved_in_db,
                )
                .await?;
                let _ = sqlx::query(
                    "UPDATE quota_reservations SET status='released', released_at=NOW(), reason='upstream_failed', updated_at=NOW() WHERE id=$1 AND status='reserved'",
                )
                .bind(reservation_id)
                .execute(&mut *tx)
                .await;
                let _ = sqlx::query(
                    "UPDATE delivery_download_sessions SET status='failed', failure_code='object_fetch_failed', failure_message=$2, updated_at=NOW() WHERE id=$1",
                )
                .bind(token_id)
                .bind(err.to_string())
                .execute(&mut *tx)
                .await;
                let _ = sqlx::query(
                    r#"INSERT INTO delivery_download_access_logs (
                         id, session_id, grant_id, entitlement_id, token_id, buyer_id, seller_id,
                         asset_id, asset_version_id, request_id, request_ip, user_agent, method, path,
                         status, http_status, bytes_sent, failure_code, failure_message,
                         started_at, completed_at, latency_ms, created_at
                       ) VALUES (
                         $1,$2,$3,$4,$5,$6,$7,
                         $8,$9,$10,$11::inet,$12,'GET','/api/v1/delivery/downloads/{token}',
                         'failed',502,0,'object_fetch_failed',$13,
                         NOW(),NOW(),0,NOW()
                       )"#,
                )
                .bind(Uuid::now_v7())
                .bind(token_id)
                .bind(grant_id)
                .bind(entitlement_id)
                .bind(token_id)
                .bind(buyer_id)
                .bind(seller_id)
                .bind(asset_id)
                .bind(asset_version_id)
                .bind(&request_id)
                .bind(request_ip.as_deref())
                .bind(user_agent.as_deref())
                .bind(err.to_string())
                .execute(&mut *tx)
                .await;
                let _ = self
                    .insert_outbox_in_tx(
                        &mut tx,
                        "quota.released.v1",
                        "quota_reservation",
                        Some(reservation_id),
                        Some(buyer_id),
                        Some(request_id.as_str()),
                        request_causation,
                        json!({
                            "quota_reservation_id": reservation_id,
                            "download_session_id": token_id,
                            "grant_id": grant_id,
                            "entitlement_id": entitlement_id,
                            "quota_key": "download_count",
                            "units": 1,
                            "reason": "upstream_failed"
                        }),
                    )
                    .await;
                let _ = self
                    .insert_outbox_in_tx(
                        &mut tx,
                        "download.failed.v1",
                        "download_session",
                        Some(token_id),
                        Some(buyer_id),
                        Some(request_id.as_str()),
                        request_causation,
                        json!({
                            "download_session_id": token_id,
                            "grant_id": grant_id,
                            "entitlement_id": entitlement_id,
                            "request_id": request_id,
                            "failure_code": "object_fetch_failed",
                            "failure_message": err.to_string()
                        }),
                    )
                    .await;
                let _ = tx.commit().await;
                return Err(err);
            }
        };
        let (range_start, range_end, response_bytes, status_code, content_range) =
            match resolve_download_range(
                range_header.as_deref(),
                allow_range,
                &bytes,
                i64::try_from(bytes.len()).map_err(|_| AppLicenseError::Internal)?,
            ) {
                Ok(v) => v,
                Err(err) => {
                    self.release_download_quota_atomic(
                        grant_id,
                        entitlement_id,
                        quota_decision.reserved_in_db,
                    )
                    .await?;
                    let _ = sqlx::query(
                        "UPDATE quota_reservations SET status='released', released_at=NOW(), reason='invalid_range', updated_at=NOW() WHERE id=$1 AND status='reserved'",
                    )
                    .bind(reservation_id)
                    .execute(&mut *tx)
                    .await;
                    let _ = sqlx::query(
                        "UPDATE delivery_download_sessions SET status='failed', failure_code='invalid_range', failure_message=$2, updated_at=NOW() WHERE id=$1",
                    )
                    .bind(token_id)
                    .bind(err.to_string())
                    .execute(&mut *tx)
                    .await;
                    let _ = sqlx::query(
                        r#"INSERT INTO delivery_download_access_logs (
                             id, session_id, grant_id, entitlement_id, token_id, buyer_id, seller_id,
                             asset_id, asset_version_id, request_id, request_ip, user_agent, method, path,
                             status, http_status, bytes_sent, failure_code, failure_message,
                             started_at, completed_at, latency_ms, created_at
                           ) VALUES (
                             $1,$2,$3,$4,$5,$6,$7,
                             $8,$9,$10,$11::inet,$12,'GET','/api/v1/delivery/downloads/{token}',
                             'failed',416,0,'invalid_range',$13,
                             NOW(),NOW(),0,NOW()
                           )"#,
                    )
                    .bind(Uuid::now_v7())
                    .bind(token_id)
                    .bind(grant_id)
                    .bind(entitlement_id)
                    .bind(token_id)
                    .bind(buyer_id)
                    .bind(seller_id)
                    .bind(asset_id)
                    .bind(asset_version_id)
                    .bind(&request_id)
                    .bind(request_ip.as_deref())
                    .bind(user_agent.as_deref())
                    .bind(err.to_string())
                    .execute(&mut *tx)
                    .await;
                    let _ = self
                        .insert_outbox_in_tx(
                            &mut tx,
                            "quota.released.v1",
                            "quota_reservation",
                            Some(reservation_id),
                            Some(buyer_id),
                            Some(request_id.as_str()),
                            request_causation,
                            json!({
                                "quota_reservation_id": reservation_id,
                                "download_session_id": token_id,
                                "grant_id": grant_id,
                                "entitlement_id": entitlement_id,
                                "quota_key": "download_count",
                                "units": 1,
                                "reason": "invalid_range"
                            }),
                        )
                        .await;
                    let _ = self
                        .insert_outbox_in_tx(
                            &mut tx,
                            "download.failed.v1",
                            "download_session",
                            Some(token_id),
                            Some(buyer_id),
                            Some(request_id.as_str()),
                            request_causation,
                            json!({
                                "download_session_id": token_id,
                                "grant_id": grant_id,
                                "entitlement_id": entitlement_id,
                                "request_id": request_id,
                                "failure_code": "invalid_range",
                                "failure_message": err.to_string()
                            }),
                        )
                        .await;
                    let _ = tx.commit().await;
                    return Err(err);
                }
            };
        let bytes_len =
            i64::try_from(response_bytes.len()).map_err(|_| AppLicenseError::Internal)?;

        sqlx::query(
            "UPDATE quota_reservations SET status='confirmed', confirmed_at=NOW(), updated_at=NOW() WHERE id=$1 AND status='reserved'",
        )
        .bind(reservation_id)
        .execute(&mut *tx)
        .await
        .map_err(|_| AppLicenseError::Internal)?;
        self.insert_outbox_in_tx(
            &mut tx,
            "quota.confirmed.v1",
            "quota_reservation",
            Some(reservation_id),
            Some(buyer_id),
            Some(request_id.as_str()),
            request_causation,
            json!({
                "quota_reservation_id": reservation_id,
                "download_session_id": token_id,
                "grant_id": grant_id,
                "entitlement_id": entitlement_id,
                "quota_key": "download_count",
                "units": 1
            }),
        )
        .await?;

        if !quota_decision.reserved_in_db {
            sqlx::query(
                "UPDATE download_entitlements SET used_downloads = used_downloads + 1, updated_at=NOW() WHERE id=$1",
            )
            .bind(entitlement_id)
            .execute(&mut *tx)
            .await
            .map_err(|_| AppLicenseError::Internal)?;
        }

        let range_log_id = Uuid::now_v7();
        sqlx::query(
            r#"INSERT INTO delivery_download_ranges (
                 id, session_id, range_start, range_end, bytes_sent, status, started_at, completed_at
               ) VALUES (
                 $1,$2,$3,$4,$5,'completed',NOW(),NOW()
               )"#,
        )
        .bind(range_log_id)
        .bind(token_id)
        .bind(range_start)
        .bind(range_end)
        .bind(bytes_len)
        .execute(&mut *tx)
        .await
        .map_err(|_| AppLicenseError::Internal)?;
        sqlx::query(
            r#"INSERT INTO delivery_download_access_logs (
                 id, session_id, grant_id, entitlement_id, token_id, buyer_id, seller_id,
                 asset_id, asset_version_id, request_id, request_ip, user_agent, method, path,
                 status, http_status, bytes_sent, started_at, completed_at, latency_ms, created_at
               ) VALUES (
                 $1,$2,$3,$4,$5,$6,$7,
                 $8,$9,$10,$11::inet,$12,'GET','/api/v1/delivery/downloads/{token}',
                 'completed',$13,$14,NOW(),NOW(),$15,NOW()
               )"#,
        )
        .bind(Uuid::now_v7())
        .bind(token_id)
        .bind(grant_id)
        .bind(entitlement_id)
        .bind(token_id)
        .bind(buyer_id)
        .bind(
            row.try_get::<Uuid, _>("seller_id")
                .map_err(|_| AppLicenseError::Internal)?,
        )
        .bind(asset_id)
        .bind(asset_version_id)
        .bind(&request_id)
        .bind(request_ip.as_deref())
        .bind(user_agent.as_deref())
        .bind(i32::from(status_code))
        .bind(bytes_len)
        .bind(0_i64)
        .execute(&mut *tx)
        .await
        .map_err(|e| {
            error!(error = ?e, "insert delivery_download_access_logs failed");
            AppLicenseError::Internal
        })?;

        self.insert_usage_event_in_tx(
            &mut tx,
            "download.completed",
            "download_entitlement",
            entitlement_id,
            Some(buyer_id),
            Some(
                row.try_get("seller_id")
                    .map_err(|_| AppLicenseError::Internal)?,
            ),
            Some(asset_id),
            Some(grant_id),
            "download_count",
            1,
            "delivery.download",
            Some(request_id.clone()),
            json!({
              "bytes_sent": bytes_len
            }),
        )
        .await
        .map_err(|e| {
            error!(error = ?e, "insert usage event for download failed");
            e
        })?;

        sqlx::query(
            "UPDATE delivery_download_sessions SET status='completed', started_at=COALESCE(started_at, NOW()), completed_at=NOW(), bytes_sent=$2, updated_at=NOW() WHERE id=$1",
        )
        .bind(token_id)
        .bind(bytes_len)
        .execute(&mut *tx)
        .await
        .map_err(|e| {
            error!(error = ?e, "update delivery_download_sessions completed failed");
            AppLicenseError::Internal
        })?;

        self.insert_outbox_in_tx(
            &mut tx,
            "download.completed.v1",
            "download_token",
            Some(token_id),
            Some(buyer_id),
            None,
            None,
            json!({
                "download_token_id": token_id,
                "grant_id": grant_id,
                "entitlement_id": entitlement_id,
                "bytes_sent": bytes_len,
                "request_id": request_id,
                "allow_range": allow_range,
                "range_start": range_start,
                "range_end": range_end
            }),
        )
        .await
        .map_err(|e| {
            error!(error = ?e, "insert outbox for download.completed.v1 failed");
            e
        })?;

        tx.commit().await.map_err(|e| {
            error!(error = ?e, "commit download consume transaction failed");
            AppLicenseError::Internal
        })?;
        Ok(DownloadDeliveryResult {
            request_id,
            filename: object_key_filename(&key),
            content_type,
            status_code,
            content_range,
            bytes: response_bytes,
        })
    }

    pub async fn list_api_access_keys_for_grant(
        &self,
        buyer_id: Uuid,
        grant_id: Uuid,
    ) -> AppLicenseResult<Vec<ApiAccessKeySummary>> {
        let rows = sqlx::query(
            r#"SELECT id, grant_id, buyer_id, key_prefix, name, status, expires_at, last_used_at, created_at, revoked_at
               FROM api_access_keys
               WHERE grant_id=$1 AND buyer_id=$2
               ORDER BY created_at DESC"#,
        )
        .bind(grant_id)
        .bind(buyer_id)
        .fetch_all(&self.pool)
        .await
        .map_err(|_| AppLicenseError::Internal)?;
        let mut out = Vec::with_capacity(rows.len());
        for row in rows {
            out.push(ApiAccessKeySummary {
                id: row.try_get("id").map_err(|_| AppLicenseError::Internal)?,
                grant_id: row
                    .try_get("grant_id")
                    .map_err(|_| AppLicenseError::Internal)?,
                buyer_id: row
                    .try_get("buyer_id")
                    .map_err(|_| AppLicenseError::Internal)?,
                key_prefix: row
                    .try_get("key_prefix")
                    .map_err(|_| AppLicenseError::Internal)?,
                name: row.try_get("name").map_err(|_| AppLicenseError::Internal)?,
                status: row
                    .try_get("status")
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
                revoked_at: row
                    .try_get("revoked_at")
                    .map_err(|_| AppLicenseError::Internal)?,
            });
        }
        Ok(out)
    }

    pub async fn create_api_access_key(
        &self,
        buyer_id: Uuid,
        grant_id: Uuid,
        name: String,
        expires_at: Option<OffsetDateTime>,
    ) -> AppLicenseResult<CreateApiAccessKeyResponse> {
        let row = sqlx::query(
            r#"SELECT g.id, g.buyer_id, g.status::text AS grant_status, l.status::text AS license_status
               FROM access_grants g
               JOIN licenses l ON l.id = g.license_id
               WHERE g.id=$1
               LIMIT 1"#,
        )
        .bind(grant_id)
        .fetch_optional(&self.pool)
        .await
        .map_err(|_| AppLicenseError::Internal)?
        .ok_or(AppLicenseError::NotFound)?;
        let owner: Uuid = row
            .try_get("buyer_id")
            .map_err(|_| AppLicenseError::Internal)?;
        if owner != buyer_id {
            return Err(AppLicenseError::Forbidden);
        }
        let grant_status: String = row
            .try_get("grant_status")
            .map_err(|_| AppLicenseError::Internal)?;
        let license_status: String = row
            .try_get("license_status")
            .map_err(|_| AppLicenseError::Internal)?;
        if grant_status != "active" || license_status != "active" {
            return Err(AppLicenseError::Unprocessable(
                "grant/license not active".to_string(),
            ));
        }

        let raw = self.generate_api_key();
        let key_hash = self.hash_token(&raw)?;
        let prefix = raw.split('.').next().unwrap_or_default().to_string();
        let key_id = Uuid::now_v7();
        sqlx::query(
            r#"INSERT INTO api_access_keys (
                 id, grant_id, buyer_id, key_prefix, key_hash, name, status, expires_at, created_at
               ) VALUES ($1,$2,$3,$4,$5,$6,'active',$7,NOW())"#,
        )
        .bind(key_id)
        .bind(grant_id)
        .bind(buyer_id)
        .bind(&prefix)
        .bind(&key_hash)
        .bind(&name)
        .bind(expires_at)
        .execute(&self.pool)
        .await
        .map_err(map_sqlx_error)?;

        if let Some(redis) = &self.redis {
            let _ = redis
                .set_string_ex(
                    &self.gateway_api_key_prefix_cache_key(&prefix),
                    &key_id.to_string(),
                    Duration::from_secs(300),
                )
                .await;
        }

        Ok(CreateApiAccessKeyResponse {
            id: key_id,
            name,
            key: raw,
            prefix,
            expires_at,
        })
    }

    pub async fn revoke_api_access_key(
        &self,
        buyer_id: Uuid,
        grant_id: Uuid,
        key_id: Uuid,
    ) -> AppLicenseResult<()> {
        let updated = sqlx::query(
            "UPDATE api_access_keys SET status='revoked', revoked_at=NOW() WHERE id=$1 AND grant_id=$2 AND buyer_id=$3 AND status='active' RETURNING key_hash, key_prefix",
        )
        .bind(key_id)
        .bind(grant_id)
        .bind(buyer_id)
        .fetch_optional(&self.pool)
        .await
        .map_err(|_| AppLicenseError::Internal)?;
        let row = if let Some(row) = updated {
            row
        } else {
            return Err(AppLicenseError::NotFound);
        };
        let key_hash: String = row
            .try_get("key_hash")
            .map_err(|_| AppLicenseError::Internal)?;
        let key_prefix: String = row
            .try_get("key_prefix")
            .map_err(|_| AppLicenseError::Internal)?;
        self.bump_api_access_key_revocation_version_cache(key_id)
            .await;
        self.invalidate_api_key_auth_cache_by_hash(&key_hash).await;
        if let Some(redis) = &self.redis {
            let _ = redis
                .del(&self.gateway_api_key_prefix_cache_key(&key_prefix))
                .await;
        }
        Ok(())
    }

    pub async fn create_api_provider_connection_for_seller(
        &self,
        seller_id: Uuid,
        input: CreateApiProviderConnectionInput,
    ) -> AppLicenseResult<ApiProviderConnectionSummary> {
        let provider_mode = input.provider_mode.trim().to_ascii_lowercase();
        if provider_mode != "hosted" && provider_mode != "proxy" {
            return Err(AppLicenseError::InvalidInput(
                "provider_mode must be hosted or proxy".to_string(),
            ));
        }
        let auth_type = input
            .auth_type
            .unwrap_or_else(|| "none".to_string())
            .trim()
            .to_ascii_lowercase();
        if !matches!(
            auth_type.as_str(),
            "none" | "bearer" | "basic" | "api_key_header"
        ) {
            return Err(AppLicenseError::InvalidInput(
                "auth_type must be none/bearer/basic/api_key_header".to_string(),
            ));
        }
        let name = input.name.trim();
        if name.is_empty() {
            return Err(AppLicenseError::InvalidInput(
                "provider name is required".to_string(),
            ));
        }
        let base_url = input.base_url.as_deref().map(str::trim).and_then(|v| {
            if v.is_empty() {
                None
            } else {
                Some(v.to_string())
            }
        });
        if provider_mode == "proxy" && base_url.is_none() {
            return Err(AppLicenseError::InvalidInput(
                "proxy mode requires base_url".to_string(),
            ));
        }
        if let Some(url) = base_url.as_deref() {
            Url::parse(url).map_err(|_| {
                AppLicenseError::InvalidInput("base_url must be a valid url".to_string())
            })?;
        }

        let owner = sqlx::query_scalar::<_, Uuid>(
            "SELECT owner_user_id FROM data_assets WHERE id=$1 AND deleted_at IS NULL LIMIT 1",
        )
        .bind(input.asset_id)
        .fetch_optional(&self.pool)
        .await
        .map_err(|_| AppLicenseError::Internal)?
        .ok_or(AppLicenseError::NotFound)?;
        if owner != seller_id {
            return Err(AppLicenseError::Forbidden);
        }

        let encrypted_credentials = if auth_type == "none" {
            None
        } else {
            let plain = input.credentials.unwrap_or_else(|| json!({}));
            if !plain.is_object() {
                return Err(AppLicenseError::InvalidInput(
                    "credentials must be a json object".to_string(),
                ));
            }
            Some(encrypt_provider_credentials(
                &self.config.token.pepper,
                &plain,
            )?)
        };

        let row = sqlx::query(
            r#"INSERT INTO api_provider_connections (
                 id, seller_id, asset_id, provider_mode, name, base_url, auth_type, encrypted_credentials,
                 status, health_status, created_at, updated_at
               ) VALUES (
                 $1,$2,$3,$4,$5,$6,$7,$8,
                 'active','healthy',NOW(),NOW()
               )
               RETURNING id, seller_id, asset_id, provider_mode, name, base_url, auth_type, status, health_status, created_at, updated_at"#,
        )
        .bind(Uuid::now_v7())
        .bind(seller_id)
        .bind(input.asset_id)
        .bind(&provider_mode)
        .bind(name)
        .bind(base_url)
        .bind(&auth_type)
        .bind(encrypted_credentials)
        .fetch_one(&self.pool)
        .await
        .map_err(map_sqlx_error)?;

        Ok(ApiProviderConnectionSummary {
            id: row.try_get("id").map_err(|_| AppLicenseError::Internal)?,
            seller_id: row
                .try_get("seller_id")
                .map_err(|_| AppLicenseError::Internal)?,
            asset_id: row
                .try_get("asset_id")
                .map_err(|_| AppLicenseError::Internal)?,
            provider_mode: row
                .try_get("provider_mode")
                .map_err(|_| AppLicenseError::Internal)?,
            name: row.try_get("name").map_err(|_| AppLicenseError::Internal)?,
            base_url: row
                .try_get("base_url")
                .map_err(|_| AppLicenseError::Internal)?,
            auth_type: row
                .try_get("auth_type")
                .map_err(|_| AppLicenseError::Internal)?,
            status: row
                .try_get("status")
                .map_err(|_| AppLicenseError::Internal)?,
            health_status: row
                .try_get("health_status")
                .map_err(|_| AppLicenseError::Internal)?,
            created_at: row
                .try_get("created_at")
                .map_err(|_| AppLicenseError::Internal)?,
            updated_at: row
                .try_get("updated_at")
                .map_err(|_| AppLicenseError::Internal)?,
        })
    }

    pub async fn create_api_endpoint_spec_for_seller(
        &self,
        seller_id: Uuid,
        provider_connection_id: Uuid,
        input: CreateApiEndpointSpecInput,
    ) -> AppLicenseResult<ApiEndpointSpecSummary> {
        let provider_row = sqlx::query(
            r#"SELECT id, seller_id, asset_id, provider_mode, status
               FROM api_provider_connections
               WHERE id=$1
               LIMIT 1"#,
        )
        .bind(provider_connection_id)
        .fetch_optional(&self.pool)
        .await
        .map_err(|_| AppLicenseError::Internal)?
        .ok_or(AppLicenseError::NotFound)?;
        let provider_seller_id: Uuid = provider_row
            .try_get("seller_id")
            .map_err(|_| AppLicenseError::Internal)?;
        if provider_seller_id != seller_id {
            return Err(AppLicenseError::Forbidden);
        }
        let provider_status: String = provider_row
            .try_get("status")
            .map_err(|_| AppLicenseError::Internal)?;
        if provider_status != "active" {
            return Err(AppLicenseError::Unprocessable(
                "provider connection is not active".to_string(),
            ));
        }
        let asset_id: Uuid = provider_row
            .try_get("asset_id")
            .map_err(|_| AppLicenseError::Internal)?;
        let provider_mode: String = provider_row
            .try_get("provider_mode")
            .map_err(|_| AppLicenseError::Internal)?;

        let endpoint_key = input.endpoint_key.trim();
        if endpoint_key.is_empty() {
            return Err(AppLicenseError::InvalidInput(
                "endpoint_key is required".to_string(),
            ));
        }
        let title = input.title.trim();
        if title.is_empty() {
            return Err(AppLicenseError::InvalidInput(
                "title is required".to_string(),
            ));
        }
        let public_path = input.public_path.trim();
        if public_path.is_empty() || !public_path.starts_with('/') {
            return Err(AppLicenseError::InvalidInput(
                "public_path must start with '/'".to_string(),
            ));
        }
        let method = input.method.trim().to_ascii_uppercase();
        if method != "GET" && method != "POST" {
            return Err(AppLicenseError::InvalidInput(
                "method must be GET or POST".to_string(),
            ));
        }
        let description = input.description.as_deref().map(str::trim).and_then(|v| {
            if v.is_empty() {
                None
            } else {
                Some(v.to_string())
            }
        });
        let upstream_path = input.upstream_path.as_deref().map(str::trim).and_then(|v| {
            if v.is_empty() {
                None
            } else {
                Some(v.to_string())
            }
        });
        let hosted_query_template = input
            .hosted_query_template
            .as_deref()
            .map(str::trim)
            .and_then(|v| {
                if v.is_empty() {
                    None
                } else {
                    Some(v.to_string())
                }
            });
        let hosted_clickhouse_database = input
            .hosted_clickhouse_database
            .as_deref()
            .map(str::trim)
            .and_then(|v| {
                if v.is_empty() {
                    None
                } else {
                    Some(v.to_string())
                }
            });
        let hosted_clickhouse_view = input
            .hosted_clickhouse_view
            .as_deref()
            .map(str::trim)
            .and_then(|v| {
                if v.is_empty() {
                    None
                } else {
                    Some(v.to_string())
                }
            });
        if provider_mode == "proxy" {
            if upstream_path.is_none() {
                return Err(AppLicenseError::InvalidInput(
                    "proxy endpoint requires upstream_path".to_string(),
                ));
            }
        } else if hosted_query_template.is_none() {
            return Err(AppLicenseError::InvalidInput(
                "hosted endpoint requires hosted_query_template".to_string(),
            ));
        } else if hosted_clickhouse_database.is_none() || hosted_clickhouse_view.is_none() {
            return Err(AppLicenseError::InvalidInput(
                "hosted endpoint requires hosted_clickhouse_database and hosted_clickhouse_view"
                    .to_string(),
            ));
        }
        if input.max_rows_default.is_some_and(|v| v <= 0) {
            return Err(AppLicenseError::InvalidInput(
                "max_rows_default must be > 0".to_string(),
            ));
        }
        if input.max_response_bytes_default.is_some_and(|v| v <= 0) {
            return Err(AppLicenseError::InvalidInput(
                "max_response_bytes_default must be > 0".to_string(),
            ));
        }
        let request_schema = input.request_schema.clone();
        let response_schema = input.response_schema.clone();
        let allowed_headers = input.allowed_headers.clone().unwrap_or_default();
        let blocked_headers = if let Some(v) = input.blocked_headers {
            v
        } else {
            vec![
                "host".to_string(),
                "authorization".to_string(),
                "x-forwarded-for".to_string(),
                "x-real-ip".to_string(),
            ]
        };

        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(|_| AppLicenseError::Internal)?;

        let row = sqlx::query(
            r#"INSERT INTO api_endpoint_specs (
                 id, provider_connection_id, asset_id, seller_id, endpoint_key, title, description, provider_mode,
                 public_path, upstream_path, method, request_schema, response_schema,
                 hosted_query_template, hosted_clickhouse_database, hosted_clickhouse_view,
                 allowed_headers, blocked_headers, max_rows_default, max_response_bytes_default, status, created_at, updated_at
               ) VALUES (
                 $1,$2,$3,$4,$5,$6,$7,$8,
                 $9,$10,$11,$12,$13,
                 $14,$15,$16,
                 $17,$18,$19,$20,'active',NOW(),NOW()
               )
               RETURNING id, provider_connection_id, asset_id, seller_id, endpoint_key, title, description, provider_mode,
                         public_path, upstream_path, method, max_rows_default, max_response_bytes_default, status, created_at, updated_at"#,
        )
        .bind(Uuid::now_v7())
        .bind(provider_connection_id)
        .bind(asset_id)
        .bind(seller_id)
        .bind(endpoint_key)
        .bind(title)
        .bind(description)
        .bind(&provider_mode)
        .bind(public_path)
        .bind(upstream_path)
        .bind(&method)
        .bind(request_schema.clone())
        .bind(response_schema.clone())
        .bind(hosted_query_template)
        .bind(hosted_clickhouse_database.clone())
        .bind(hosted_clickhouse_view.clone())
        .bind(allowed_headers.clone())
        .bind(blocked_headers.clone())
        .bind(input.max_rows_default)
        .bind(input.max_response_bytes_default)
        .fetch_one(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;

        let endpoint_id: Uuid = row.try_get("id").map_err(|_| AppLicenseError::Internal)?;
        if provider_mode == "hosted" {
            let sql_template = input.hosted_query_template.clone().ok_or_else(|| {
                AppLicenseError::InvalidInput("missing hosted_query_template".to_string())
            })?;
            let clickhouse_database = hosted_clickhouse_database.clone().ok_or_else(|| {
                AppLicenseError::InvalidInput("missing hosted_clickhouse_database".to_string())
            })?;
            let clickhouse_view = hosted_clickhouse_view.clone().ok_or_else(|| {
                AppLicenseError::InvalidInput("missing hosted_clickhouse_view".to_string())
            })?;
            sqlx::query(
                r#"INSERT INTO api_hosted_query_templates (
                     id, endpoint_id, template_version, sql_template,
                     clickhouse_database, clickhouse_view,
                     parameter_schema, response_schema, max_rows, max_response_bytes, max_execution_time_ms,
                     status, created_by, reviewed_by, reviewed_at, created_at, updated_at
                   ) VALUES (
                     $1,$2,1,$3,
                     $4,$5,
                     $6,$7,$8,$9,$10,
                     'active',$11,$11,NOW(),NOW(),NOW()
                   )
                   ON CONFLICT (endpoint_id, template_version) DO NOTHING"#,
            )
            .bind(Uuid::now_v7())
            .bind(endpoint_id)
            .bind(sql_template)
            .bind(clickhouse_database)
            .bind(clickhouse_view)
            .bind(request_schema.clone())
            .bind(response_schema.clone())
            .bind(input.max_rows_default.unwrap_or(1000))
            .bind(input.max_response_bytes_default.unwrap_or(10 * 1024 * 1024))
            .bind(10_000_i32)
            .bind(seller_id)
            .execute(&mut *tx)
            .await
            .map_err(map_sqlx_error)?;
        } else if provider_mode == "proxy" {
            sqlx::query(
                r#"INSERT INTO api_proxy_policies (
                     id, endpoint_id, provider_connection_id, upstream_method, upstream_path,
                     request_schema, response_schema, allowed_query_params, allowed_request_headers, blocked_request_headers,
                     timeout_ms, max_request_bytes, max_response_bytes,
                     retry_policy, circuit_breaker_policy, status, created_at, updated_at
                   ) VALUES (
                     $1,$2,$3,$4,$5,
                     $6,$7,$8,$9,$10,
                     $11,$12,$13,
                     '{"enabled":false}'::jsonb,'{"enabled":false}'::jsonb,'active',NOW(),NOW()
                   )
                   ON CONFLICT (endpoint_id) DO UPDATE SET
                     provider_connection_id=EXCLUDED.provider_connection_id,
                     upstream_method=EXCLUDED.upstream_method,
                     upstream_path=EXCLUDED.upstream_path,
                     request_schema=EXCLUDED.request_schema,
                     response_schema=EXCLUDED.response_schema,
                     allowed_query_params=EXCLUDED.allowed_query_params,
                     allowed_request_headers=EXCLUDED.allowed_request_headers,
                     blocked_request_headers=EXCLUDED.blocked_request_headers,
                     timeout_ms=EXCLUDED.timeout_ms,
                     max_request_bytes=EXCLUDED.max_request_bytes,
                     max_response_bytes=EXCLUDED.max_response_bytes,
                     status='active',
                     updated_at=NOW()"#,
            )
            .bind(Uuid::now_v7())
            .bind(endpoint_id)
            .bind(provider_connection_id)
            .bind(method)
            .bind(input.upstream_path.clone().unwrap_or_default())
            .bind(request_schema)
            .bind(response_schema)
            .bind(Vec::<String>::new())
            .bind(allowed_headers.clone())
            .bind(blocked_headers.clone())
            .bind(10_000_i32)
            .bind(1_048_576_i64)
            .bind(input.max_response_bytes_default.unwrap_or(10 * 1024 * 1024))
            .execute(&mut *tx)
            .await
            .map_err(map_sqlx_error)?;
        }

        tx.commit().await.map_err(|_| AppLicenseError::Internal)?;

        Ok(ApiEndpointSpecSummary {
            id: endpoint_id,
            provider_connection_id: row
                .try_get("provider_connection_id")
                .map_err(|_| AppLicenseError::Internal)?,
            asset_id: row
                .try_get("asset_id")
                .map_err(|_| AppLicenseError::Internal)?,
            seller_id: row
                .try_get("seller_id")
                .map_err(|_| AppLicenseError::Internal)?,
            endpoint_key: row
                .try_get("endpoint_key")
                .map_err(|_| AppLicenseError::Internal)?,
            title: row
                .try_get("title")
                .map_err(|_| AppLicenseError::Internal)?,
            description: row
                .try_get("description")
                .map_err(|_| AppLicenseError::Internal)?,
            provider_mode: row
                .try_get("provider_mode")
                .map_err(|_| AppLicenseError::Internal)?,
            public_path: row
                .try_get("public_path")
                .map_err(|_| AppLicenseError::Internal)?,
            upstream_path: row
                .try_get("upstream_path")
                .map_err(|_| AppLicenseError::Internal)?,
            method: row
                .try_get("method")
                .map_err(|_| AppLicenseError::Internal)?,
            max_rows_default: row
                .try_get("max_rows_default")
                .map_err(|_| AppLicenseError::Internal)?,
            max_response_bytes_default: row
                .try_get("max_response_bytes_default")
                .map_err(|_| AppLicenseError::Internal)?,
            status: row
                .try_get("status")
                .map_err(|_| AppLicenseError::Internal)?,
            created_at: row
                .try_get("created_at")
                .map_err(|_| AppLicenseError::Internal)?,
            updated_at: row
                .try_get("updated_at")
                .map_err(|_| AppLicenseError::Internal)?,
        })
    }

    pub async fn check_access(
        &self,
        buyer_id: Uuid,
        input: AccessCheckInput,
    ) -> AppLicenseResult<AccessCheckResult> {
        let decision = self
            .get_access_grant_for_buyer(buyer_id, input.grant_id)
            .await
            .map(|g| g.status)
            .unwrap_or_else(|_| "not_found".to_string());
        if decision == "not_found" {
            return Ok(AccessCheckResult {
                allowed: false,
                reason: "GRANT_NOT_FOUND".to_string(),
                remaining: json!({}),
            });
        }
        let row = sqlx::query(
            r#"SELECT g.status::text AS grant_status, l.status::text AS license_status,
                      g.valid_from AS grant_valid_from, g.valid_until AS grant_valid_until,
                      l.valid_from AS license_valid_from, l.valid_until AS license_valid_until
               FROM access_grants g
               JOIN licenses l ON l.id = g.license_id
               WHERE g.id=$1 AND g.buyer_id=$2
               LIMIT 1"#,
        )
        .bind(input.grant_id)
        .bind(buyer_id)
        .fetch_optional(&self.pool)
        .await
        .map_err(|_| AppLicenseError::Internal)?
        .ok_or(AppLicenseError::NotFound)?;

        let grant_status: String = row
            .try_get("grant_status")
            .map_err(|_| AppLicenseError::Internal)?;
        let license_status: String = row
            .try_get("license_status")
            .map_err(|_| AppLicenseError::Internal)?;
        if license_status != "active" {
            return Ok(AccessCheckResult {
                allowed: false,
                reason: "LICENSE_NOT_ACTIVE".to_string(),
                remaining: json!({}),
            });
        }
        if grant_status == "revoked" {
            return Ok(AccessCheckResult {
                allowed: false,
                reason: "GRANT_REVOKED".to_string(),
                remaining: json!({}),
            });
        }
        if grant_status != "active" {
            return Ok(AccessCheckResult {
                allowed: false,
                reason: "GRANT_NOT_ACTIVE".to_string(),
                remaining: json!({}),
            });
        }
        let now = OffsetDateTime::now_utc();
        let grant_valid_from: OffsetDateTime = row
            .try_get("grant_valid_from")
            .map_err(|_| AppLicenseError::Internal)?;
        let grant_valid_until: Option<OffsetDateTime> = row
            .try_get("grant_valid_until")
            .map_err(|_| AppLicenseError::Internal)?;
        let license_valid_from: OffsetDateTime = row
            .try_get("license_valid_from")
            .map_err(|_| AppLicenseError::Internal)?;
        let license_valid_until: Option<OffsetDateTime> = row
            .try_get("license_valid_until")
            .map_err(|_| AppLicenseError::Internal)?;
        if now < grant_valid_from || now < license_valid_from {
            return Ok(AccessCheckResult {
                allowed: false,
                reason: "GRANT_NOT_STARTED".to_string(),
                remaining: json!({}),
            });
        }
        if grant_valid_until.is_some_and(|v| now >= v)
            || license_valid_until.is_some_and(|v| now >= v)
        {
            return Ok(AccessCheckResult {
                allowed: false,
                reason: "GRANT_EXPIRED".to_string(),
                remaining: json!({}),
            });
        }
        Ok(AccessCheckResult {
            allowed: true,
            reason: "OK".to_string(),
            remaining: json!({}),
        })
    }

    pub async fn invoke_gateway(
        &self,
        raw_api_key: &str,
        input: GatewayInvokeInput,
    ) -> AppLicenseResult<GatewayCallResult> {
        let request_id = input
            .request_id
            .clone()
            .unwrap_or_else(|| Uuid::now_v7().to_string());
        let (key_id, buyer_id, grant_id) = self.lookup_api_key(raw_api_key).await?;
        let entry = self
            .load_gateway_entry(grant_id, &input.endpoint_key, &input.method)
            .await?;
        let idempotency_key = input
            .idempotency_key
            .as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .map(ToOwned::to_owned);
        let query_hash = (!input.query.is_null())
            .then(|| hash_json_value(&input.query))
            .map(Some)
            .unwrap_or(None);
        let body_hash = (!input.body.is_null())
            .then(|| hash_json_value(&input.body))
            .map(Some)
            .unwrap_or(None);
        let gateway_request_id = Uuid::now_v7();
        let method_upper = input.method.to_ascii_uppercase();
        let request_causation = parse_uuid_opt(&request_id);

        let mut initial_tx = self
            .pool
            .begin()
            .await
            .map_err(|_| AppLicenseError::Internal)?;
        sqlx::query(
            r#"INSERT INTO api_gateway_requests (
                 id, request_id, idempotency_key, api_key_id, grant_id, entitlement_id, endpoint_id,
                 buyer_id, seller_id, asset_id, asset_version_id, provider_mode, method, path,
                 query_hash, body_hash, request_ip, user_agent, status, charge_policy,
                 charged, charge_units, created_at
               ) VALUES (
                 $1,$2,$3,$4,$5,$6,$7,
                 $8,$9,$10,$11,$12,$13,$14,
                 $15,$16,$17::inet,$18,'accepted',$19,
                 false,0,NOW()
               )"#,
        )
        .bind(gateway_request_id)
        .bind(&request_id)
        .bind(idempotency_key.as_deref())
        .bind(key_id)
        .bind(grant_id)
        .bind(entry.entitlement_id)
        .bind(entry.endpoint_id)
        .bind(buyer_id)
        .bind(entry.seller_id)
        .bind(entry.asset_id)
        .bind(entry.asset_version_id)
        .bind(&entry.provider_mode)
        .bind(&method_upper)
        .bind(&entry.public_path)
        .bind(query_hash.as_deref())
        .bind(body_hash.as_deref())
        .bind(input.request_ip.as_deref())
        .bind(input.user_agent.as_deref())
        .bind(&entry.charge_policy)
        .execute(&mut *initial_tx)
        .await
        .map_err(map_sqlx_error)?;
        self.insert_outbox_in_tx(
            &mut initial_tx,
            "api.request.accepted.v1",
            "api_gateway_request",
            Some(gateway_request_id),
            Some(buyer_id),
            Some(request_id.as_str()),
            request_causation,
            json!({
                "gateway_request_id": gateway_request_id,
                "request_id": request_id,
                "grant_id": grant_id,
                "entitlement_id": entry.entitlement_id,
                "endpoint_id": entry.endpoint_id,
                "provider_mode": entry.provider_mode
            }),
        )
        .await?;
        initial_tx
            .commit()
            .await
            .map_err(|_| AppLicenseError::Internal)?;

        if let Err(err) = self
            .enforce_gateway_prechecks(&entry, input.request_ip.as_deref())
            .await
        {
            let (deny_reason, http_status) = match &err {
                AppLicenseError::Forbidden => ("forbidden", 403_i32),
                AppLicenseError::Conflict(msg) if msg.contains("rate limited") => {
                    ("rate_limited", 429_i32)
                }
                AppLicenseError::Conflict(_) => ("conflict", 409_i32),
                AppLicenseError::Unprocessable(_) => ("unprocessable", 422_i32),
                _ => ("denied", 403_i32),
            };
            let mut deny_tx = self
                .pool
                .begin()
                .await
                .map_err(|_| AppLicenseError::Internal)?;
            sqlx::query(
                "UPDATE api_gateway_requests SET status='denied', deny_reason=$2, failure_code=$3, failure_message=$4, completed_at=NOW() WHERE id=$1",
            )
            .bind(gateway_request_id)
            .bind(deny_reason)
            .bind(deny_reason)
            .bind(err.to_string())
            .execute(&mut *deny_tx)
            .await
            .map_err(|_| AppLicenseError::Internal)?;
            sqlx::query(
                r#"INSERT INTO api_call_access_logs (
                     id, gateway_request_id, request_id, grant_id, entitlement_id, endpoint_id, api_key_id,
                     buyer_id, seller_id, asset_id, provider_mode, method, path, request_ip, user_agent,
                     status, http_status, deny_reason, charged, charge_units, latency_ms, failure_code,
                     failure_message, created_at, completed_at
                   ) VALUES (
                     $1,$2,$3,$4,$5,$6,$7,
                     $8,$9,$10,$11,$12,$13,$14::inet,$15,
                     'denied',$16,$17,false,0,0,$18,
                     $19,NOW(),NOW()
                   )"#,
            )
            .bind(Uuid::now_v7())
            .bind(gateway_request_id)
            .bind(&request_id)
            .bind(grant_id)
            .bind(entry.entitlement_id)
            .bind(entry.endpoint_id)
            .bind(key_id)
            .bind(buyer_id)
            .bind(entry.seller_id)
            .bind(entry.asset_id)
            .bind(&entry.provider_mode)
            .bind(&method_upper)
            .bind(&entry.public_path)
            .bind(input.request_ip.as_deref())
            .bind(input.user_agent.as_deref())
            .bind(http_status)
            .bind(deny_reason)
            .bind(deny_reason)
            .bind(err.to_string())
            .execute(&mut *deny_tx)
            .await
            .map_err(|_| AppLicenseError::Internal)?;
            self.insert_outbox_in_tx(
                &mut deny_tx,
                "api.request.denied.v1",
                "api_gateway_request",
                Some(gateway_request_id),
                Some(buyer_id),
                Some(request_id.as_str()),
                request_causation,
                json!({
                    "gateway_request_id": gateway_request_id,
                    "request_id": request_id,
                    "grant_id": grant_id,
                    "entitlement_id": entry.entitlement_id,
                    "endpoint_id": entry.endpoint_id,
                    "deny_reason": deny_reason
                }),
            )
            .await?;
            deny_tx
                .commit()
                .await
                .map_err(|_| AppLicenseError::Internal)?;
            return Err(err);
        }

        let call_started_at = std::time::Instant::now();
        let usage_units = 1i64;
        let quota_decision = self
            .consume_api_quota_atomic(
                grant_id,
                entry.entitlement_id,
                entry.endpoint_id,
                entry.max_calls,
                entry.used_calls,
            )
            .await?;
        if !quota_decision.allowed {
            let mut quota_exhausted_tx = self
                .pool
                .begin()
                .await
                .map_err(|_| AppLicenseError::Internal)?;
            sqlx::query(
                "UPDATE api_gateway_requests SET status='denied', deny_reason='quota_exhausted', failure_code='quota_exhausted', completed_at=NOW() WHERE id=$1",
            )
            .bind(gateway_request_id)
            .execute(&mut *quota_exhausted_tx)
            .await
            .map_err(|_| AppLicenseError::Internal)?;
            sqlx::query(
                r#"INSERT INTO api_call_access_logs (
                     id, gateway_request_id, request_id, grant_id, entitlement_id, endpoint_id, api_key_id,
                     buyer_id, seller_id, asset_id, provider_mode, method, path, request_ip, user_agent,
                     status, http_status, deny_reason, charged, charge_units, latency_ms, failure_code,
                     failure_message, created_at, completed_at
                   ) VALUES (
                     $1,$2,$3,$4,$5,$6,$7,
                     $8,$9,$10,$11,$12,$13,$14::inet,$15,
                     'denied',429,'quota_exhausted',false,0,0,'quota_exhausted',
                     'api quota exhausted',NOW(),NOW()
                   )"#,
            )
            .bind(Uuid::now_v7())
            .bind(gateway_request_id)
            .bind(&request_id)
            .bind(grant_id)
            .bind(entry.entitlement_id)
            .bind(entry.endpoint_id)
            .bind(key_id)
            .bind(buyer_id)
            .bind(entry.seller_id)
            .bind(entry.asset_id)
            .bind(&entry.provider_mode)
            .bind(&method_upper)
            .bind(&entry.public_path)
            .bind(input.request_ip.as_deref())
            .bind(input.user_agent.as_deref())
            .execute(&mut *quota_exhausted_tx)
            .await
            .map_err(|_| AppLicenseError::Internal)?;
            self.insert_outbox_in_tx(
                &mut quota_exhausted_tx,
                "quota.exhausted.v1",
                "api_entitlement",
                Some(entry.entitlement_id),
                Some(buyer_id),
                Some(request_id.as_str()),
                request_causation,
                json!({
                    "gateway_request_id": gateway_request_id,
                    "grant_id": grant_id,
                    "entitlement_id": entry.entitlement_id,
                    "endpoint_id": entry.endpoint_id
                }),
            )
            .await?;
            self.insert_outbox_in_tx(
                &mut quota_exhausted_tx,
                "api.request.denied.v1",
                "api_gateway_request",
                Some(gateway_request_id),
                Some(buyer_id),
                Some(request_id.as_str()),
                request_causation,
                json!({
                    "gateway_request_id": gateway_request_id,
                    "request_id": request_id,
                    "grant_id": grant_id,
                    "entitlement_id": entry.entitlement_id,
                    "endpoint_id": entry.endpoint_id,
                    "deny_reason": "quota_exhausted"
                }),
            )
            .await?;
            quota_exhausted_tx
                .commit()
                .await
                .map_err(|_| AppLicenseError::Internal)?;
            return Err(AppLicenseError::Unprocessable(
                "api quota exhausted".to_string(),
            ));
        }

        let reservation_id = Uuid::now_v7();
        let mut reserve_tx = self
            .pool
            .begin()
            .await
            .map_err(|_| AppLicenseError::Internal)?;
        sqlx::query(
            r#"INSERT INTO quota_reservations (
                 id, grant_id, entitlement_type, entitlement_id, quota_key, units, status,
                 reason, request_id, reserved_at, expires_at, created_at, updated_at
               ) VALUES (
                 $1, $2, 'api', $3, 'api_call', 1, 'reserved',
                 $5, $4, NOW(), NOW() + INTERVAL '5 minutes', NOW(), NOW()
               )"#,
        )
        .bind(reservation_id)
        .bind(grant_id)
        .bind(entry.entitlement_id)
        .bind(format!("api:{request_id}"))
        .bind(if quota_decision.reserved_in_db {
            Some("postgres_fallback")
        } else {
            None
        })
        .execute(&mut *reserve_tx)
        .await
        .map_err(map_sqlx_error)?;

        sqlx::query(
            "UPDATE api_gateway_requests SET status='quota_reserved', quota_reservation_id=$2 WHERE id=$1",
        )
        .bind(gateway_request_id)
        .bind(reservation_id)
        .execute(&mut *reserve_tx)
        .await
        .map_err(|_| AppLicenseError::Internal)?;
        self.insert_outbox_in_tx(
            &mut reserve_tx,
            "quota.reserved.v1",
            "quota_reservation",
            Some(reservation_id),
            Some(buyer_id),
            Some(request_id.as_str()),
            request_causation,
            json!({
                "quota_reservation_id": reservation_id,
                "gateway_request_id": gateway_request_id,
                "grant_id": grant_id,
                "entitlement_id": entry.entitlement_id,
                "endpoint_id": entry.endpoint_id,
                "quota_key": "api_call",
                "units": 1
            }),
        )
        .await?;
        self.insert_outbox_in_tx(
            &mut reserve_tx,
            "api.call.started.v1",
            "api_gateway_request",
            Some(gateway_request_id),
            Some(buyer_id),
            Some(request_id.as_str()),
            request_causation,
            json!({
                "gateway_request_id": gateway_request_id,
                "request_id": request_id,
                "grant_id": grant_id,
                "entitlement_id": entry.entitlement_id,
                "endpoint_id": entry.endpoint_id,
                "provider_mode": entry.provider_mode
            }),
        )
        .await?;
        reserve_tx
            .commit()
            .await
            .map_err(|_| AppLicenseError::Internal)?;

        let invoke_result = if entry.provider_mode == "hosted" {
            self.invoke_hosted_query(&entry, &input, &request_id).await
        } else {
            self.invoke_proxy_provider(&entry, &input, &request_id)
                .await
        };

        let mut failure_code: Option<String> = None;
        let mut failure_message: Option<String> = None;
        let mut deny_reason: Option<String> = None;
        let mut provider_http_status: Option<i32> = None;

        let (status_code, response_body, response_content_type, provider_responded) =
            match invoke_result {
                Ok((code, body, content_type, provider_responded)) => {
                    provider_http_status = Some(i32::from(code));
                    (code, body, content_type, provider_responded)
                }
                Err(err) => {
                    let msg = err.to_string();
                    failure_code = Some(msg.clone());
                    failure_message = Some(msg.clone());
                    (
                        502,
                        json!({"error": msg}),
                        "application/json".to_string(),
                        false,
                    )
                }
            };

        let charged = match entry.charge_policy.as_str() {
            "on_request_accepted" => true,
            "on_provider_response" => provider_responded,
            _ => (200..300).contains(&status_code),
        };

        // TODO(phase9): support optional dual-end confirmation before final quota confirm.
        let rows_returned = response_body
            .get("data")
            .and_then(|v| v.as_array())
            .map(|a| i64::try_from(a.len()).unwrap_or(0));
        let bytes_returned =
            i64::try_from(serde_json::to_vec(&response_body).unwrap_or_default().len())
                .unwrap_or(0);
        let latency_ms = i64::try_from(call_started_at.elapsed().as_millis()).unwrap_or(0);
        let status_text = if charged { "completed" } else { "failed" };

        let mut finalize_tx = self
            .pool
            .begin()
            .await
            .map_err(|_| AppLicenseError::Internal)?;
        if charged {
            sqlx::query(
                "UPDATE quota_reservations SET status='confirmed', confirmed_at=NOW(), updated_at=NOW() WHERE id=$1 AND status='reserved'",
            )
            .bind(reservation_id)
            .execute(&mut *finalize_tx)
            .await
            .map_err(|_| AppLicenseError::Internal)?;
            if !quota_decision.reserved_in_db {
                sqlx::query(
                    "UPDATE api_entitlements SET used_calls = used_calls + 1, updated_at=NOW() WHERE id=$1",
                )
                .bind(entry.entitlement_id)
                .execute(&mut *finalize_tx)
                .await
                .map_err(|_| AppLicenseError::Internal)?;
            }
            self.insert_outbox_in_tx(
                &mut finalize_tx,
                "quota.confirmed.v1",
                "quota_reservation",
                Some(reservation_id),
                Some(buyer_id),
                Some(request_id.as_str()),
                request_causation,
                json!({
                    "quota_reservation_id": reservation_id,
                    "gateway_request_id": gateway_request_id,
                    "grant_id": grant_id,
                    "entitlement_id": entry.entitlement_id,
                    "endpoint_id": entry.endpoint_id,
                    "quota_key": "api_call",
                    "units": usage_units
                }),
            )
            .await?;
        } else {
            if quota_decision.reserved_in_db {
                sqlx::query(
                    "UPDATE api_entitlements SET used_calls = GREATEST(used_calls - 1, 0), updated_at=NOW() WHERE id=$1",
                )
                .bind(entry.entitlement_id)
                .execute(&mut *finalize_tx)
                .await
                .map_err(|_| AppLicenseError::Internal)?;
            } else if let Some(redis) = &self.redis {
                let key = format!(
                    "hermes:{}:quota:api_call:{}:{}",
                    self.env, grant_id, entry.endpoint_id
                );
                if let Err(err) = redis.release_quota_floor_zero(&key).await {
                    warn!(error = ?err, "api quota release on redis failed");
                }
            }
            sqlx::query(
                "UPDATE quota_reservations SET status='released', released_at=NOW(), reason=$2, updated_at=NOW() WHERE id=$1 AND status='reserved'",
            )
            .bind(reservation_id)
            .bind(if failure_code.is_some() {
                "upstream_failed"
            } else {
                "not_chargeable"
            })
            .execute(&mut *finalize_tx)
            .await
            .map_err(|_| AppLicenseError::Internal)?;
            self.insert_outbox_in_tx(
                &mut finalize_tx,
                "quota.released.v1",
                "quota_reservation",
                Some(reservation_id),
                Some(buyer_id),
                Some(request_id.as_str()),
                request_causation,
                json!({
                    "quota_reservation_id": reservation_id,
                    "gateway_request_id": gateway_request_id,
                    "grant_id": grant_id,
                    "entitlement_id": entry.entitlement_id,
                    "endpoint_id": entry.endpoint_id,
                    "quota_key": "api_call",
                    "units": usage_units,
                    "reason": if failure_code.is_some() { "upstream_failed" } else { "not_chargeable" }
                }),
            )
            .await?;
            if failure_code.is_none() {
                deny_reason = Some("not_chargeable".to_string());
            }
        }

        sqlx::query(
            r#"INSERT INTO api_call_access_logs (
                 id, gateway_request_id, request_id, grant_id, entitlement_id, endpoint_id, api_key_id,
                 buyer_id, seller_id, asset_id, provider_mode, method, path, request_ip, user_agent,
                 status, http_status, provider_http_status, provider_latency_ms, deny_reason,
                 charged, charge_units, rows_returned, bytes_returned, latency_ms, failure_code,
                 failure_message, created_at, completed_at
               ) VALUES (
                 $1,$2,$3,$4,$5,$6,$7,
                 $8,$9,$10,$11,$12,$13,$14::inet,$15,
                 $16,$17,$18,$19,$20,
                 $21,$22,$23,$24,$25,$26,
                 $27,NOW(),NOW()
               )"#,
        )
        .bind(Uuid::now_v7())
        .bind(gateway_request_id)
        .bind(&request_id)
        .bind(grant_id)
        .bind(entry.entitlement_id)
        .bind(entry.endpoint_id)
        .bind(key_id)
        .bind(buyer_id)
        .bind(entry.seller_id)
        .bind(entry.asset_id)
        .bind(&entry.provider_mode)
        .bind(&method_upper)
        .bind(&entry.public_path)
        .bind(input.request_ip.as_deref())
        .bind(input.user_agent.as_deref())
        .bind(status_text)
        .bind(i32::from(status_code))
        .bind(provider_http_status)
        .bind(Some(latency_ms))
        .bind(deny_reason.as_deref())
        .bind(charged)
        .bind(if charged { usage_units } else { 0 })
        .bind(rows_returned)
        .bind(Some(bytes_returned))
        .bind(latency_ms)
        .bind(failure_code.as_deref())
        .bind(failure_message.as_deref())
        .execute(&mut *finalize_tx)
        .await
        .map_err(|_| AppLicenseError::Internal)?;

        let final_status = if failure_code.is_some() {
            "failed"
        } else {
            "completed"
        };
        sqlx::query(
            "UPDATE api_gateway_requests SET status=$2, charged=$3, charge_units=$4, deny_reason=$5, failure_code=$6, failure_message=$7, completed_at=NOW() WHERE id=$1",
        )
        .bind(gateway_request_id)
        .bind(final_status)
        .bind(charged)
        .bind(if charged { usage_units } else { 0 })
        .bind(deny_reason.as_deref())
        .bind(failure_code.as_deref())
        .bind(failure_message.as_deref())
        .execute(&mut *finalize_tx)
        .await
        .map_err(|_| AppLicenseError::Internal)?;

        if charged {
            sqlx::query("UPDATE api_access_keys SET last_used_at=NOW() WHERE id=$1")
                .bind(key_id)
                .execute(&mut *finalize_tx)
                .await
                .map_err(|_| AppLicenseError::Internal)?;
            self.insert_usage_event_in_tx(
                &mut finalize_tx,
                "api.call.completed",
                "api_entitlement",
                entry.entitlement_id,
                Some(buyer_id),
                Some(entry.seller_id),
                Some(entry.asset_id),
                Some(grant_id),
                "api_call",
                1,
                "gateway.api",
                Some(request_id.clone()),
                json!({
                  "endpoint_id": entry.endpoint_id,
                  "endpoint_key": entry.endpoint_key,
                  "provider_mode": entry.provider_mode,
                  "rows_returned": rows_returned,
                  "bytes_returned": bytes_returned,
                  "latency_ms": latency_ms
                }),
            )
            .await?;
        }
        self.insert_outbox_in_tx(
            &mut finalize_tx,
            if failure_code.is_some() || !charged {
                "api.call.failed.v1"
            } else {
                "api.call.completed.v1"
            },
            "api_gateway_request",
            Some(gateway_request_id),
            Some(buyer_id),
            Some(request_id.as_str()),
            request_causation,
            json!({
                "gateway_request_id": gateway_request_id,
                "request_id": request_id,
                "grant_id": grant_id,
                "entitlement_id": entry.entitlement_id,
                "endpoint_id": entry.endpoint_id,
                "provider_mode": entry.provider_mode,
                "status_code": status_code,
                "charged": charged,
                "rows_returned": rows_returned,
                "bytes_returned": bytes_returned,
                "latency_ms": latency_ms,
                "failure_code": failure_code,
                "failure_message": failure_message
            }),
        )
        .await?;
        finalize_tx
            .commit()
            .await
            .map_err(|_| AppLicenseError::Internal)?;

        Ok(GatewayCallResult {
            request_id,
            status_code,
            body: response_body,
            content_type: response_content_type,
        })
    }

    async fn lookup_api_key(&self, raw_api_key: &str) -> AppLicenseResult<(Uuid, Uuid, Uuid)> {
        let key_hash = self.hash_token(raw_api_key)?;
        let cache_key = self.api_key_auth_cache_key_by_hash(&key_hash);
        if let Some(redis) = &self.redis
            && let Ok(Some(cached)) = redis.get_json::<ApiKeyAuthCacheEntry>(&cache_key).await
        {
            if self.is_api_key_cache_entry_valid(redis, &cached).await {
                return Ok((cached.key_id, cached.buyer_id, cached.grant_id));
            }
            let _ = redis.del(&cache_key).await;
        }

        let prefix = raw_api_key
            .split('.')
            .next()
            .ok_or(AppLicenseError::Unauthorized)?
            .to_string();
        let rows = sqlx::query(
            r#"SELECT k.id, k.grant_id, k.buyer_id, k.key_hash, k.status, k.expires_at, g.license_id
               FROM api_access_keys k
               JOIN access_grants g ON g.id = k.grant_id
               WHERE k.key_prefix = $1
               ORDER BY k.created_at DESC"#,
        )
        .bind(&prefix)
        .fetch_all(&self.pool)
        .await
        .map_err(|_| AppLicenseError::Internal)?;
        let now = OffsetDateTime::now_utc();
        for row in rows {
            let stored_hash: String = row
                .try_get("key_hash")
                .map_err(|_| AppLicenseError::Internal)?;
            let status: String = row
                .try_get("status")
                .map_err(|_| AppLicenseError::Internal)?;
            let expires_at: Option<OffsetDateTime> = row
                .try_get("expires_at")
                .map_err(|_| AppLicenseError::Internal)?;
            if status != "active" {
                continue;
            }
            if expires_at.is_some_and(|v| now >= v) {
                continue;
            }
            if stored_hash
                .as_bytes()
                .ct_eq(key_hash.as_bytes())
                .unwrap_u8()
                == 1
            {
                let id: Uuid = row.try_get("id").map_err(|_| AppLicenseError::Internal)?;
                let grant_id: Uuid = row
                    .try_get("grant_id")
                    .map_err(|_| AppLicenseError::Internal)?;
                let buyer_id: Uuid = row
                    .try_get("buyer_id")
                    .map_err(|_| AppLicenseError::Internal)?;
                let license_id: Uuid = row
                    .try_get("license_id")
                    .map_err(|_| AppLicenseError::Internal)?;
                if let Some(redis) = &self.redis {
                    let license_revocation_version = self
                        .read_cache_version(redis, &self.revocation_version_key(license_id))
                        .await;
                    let grant_revocation_version = self
                        .read_cache_version(redis, &self.grant_revocation_version_key(grant_id))
                        .await;
                    let api_key_revocation_version = self
                        .read_cache_version(redis, &self.api_access_key_revocation_version_key(id))
                        .await;
                    let cache = ApiKeyAuthCacheEntry {
                        key_id: id,
                        buyer_id,
                        grant_id,
                        license_id,
                        expires_at,
                        license_revocation_version,
                        grant_revocation_version,
                        api_key_revocation_version,
                    };
                    let _ = redis
                        .set_json_ex(&cache_key, &cache, Duration::from_secs(30))
                        .await;
                    let _ = redis
                        .set_string_ex(
                            &self.gateway_api_key_prefix_cache_key(&prefix),
                            &id.to_string(),
                            Duration::from_secs(300),
                        )
                        .await;
                }
                return Ok((id, buyer_id, grant_id));
            }
        }
        Err(AppLicenseError::Unauthorized)
    }

    async fn load_gateway_entry(
        &self,
        grant_id: Uuid,
        endpoint_key: &str,
        method: &str,
    ) -> AppLicenseResult<GatewayEntry> {
        let row = sqlx::query(
            r#"SELECT
                  e.id AS entitlement_id,
                  e.endpoint_id,
                  e.provider_mode,
                  e.max_calls,
                  e.used_calls,
                  e.rate_limit_per_minute,
                  e.rate_limit_per_hour,
                  e.max_rows_per_call,
                  e.max_response_bytes,
                  e.timeout_ms,
                  e.charge_policy,
                  e.allowed_ip_cidrs,
                  e.status AS entitlement_status,
                  s.endpoint_key,
                  s.public_path,
                  s.upstream_path,
                  s.method,
                  s.request_schema,
                  s.response_schema,
                  s.hosted_query_template,
                  s.hosted_clickhouse_database,
                  s.hosted_clickhouse_view,
                  s.provider_mode AS endpoint_provider_mode,
                  s.status AS endpoint_status,
                  c.base_url,
                  c.auth_type,
                  c.encrypted_credentials,
                  c.status AS connection_status,
                  ht.id AS hosted_template_id,
                  ht.sql_template AS hosted_sql_template,
                  ht.clickhouse_database AS hosted_database,
                  ht.clickhouse_view AS hosted_view,
                  ht.parameter_schema AS hosted_parameter_schema,
                  ht.response_schema AS hosted_response_schema,
                  ht.max_rows AS hosted_max_rows,
                  ht.max_response_bytes AS hosted_max_response_bytes,
                  ht.max_execution_time_ms AS hosted_max_execution_time_ms,
                  pp.id AS proxy_policy_id,
                  pp.upstream_method,
                  pp.upstream_path AS policy_upstream_path,
                  pp.request_schema AS proxy_request_schema,
                  pp.response_schema AS proxy_response_schema,
                  pp.allowed_query_params,
                  pp.allowed_request_headers,
                  pp.blocked_request_headers,
                  pp.timeout_ms AS proxy_timeout_ms,
                  pp.max_request_bytes,
                  pp.max_response_bytes AS proxy_max_response_bytes,
                  g.seller_id,
                  g.asset_id,
                  g.asset_version_id,
                  g.status::text AS grant_status,
                  l.status::text AS license_status
               FROM api_entitlements e
               JOIN api_endpoint_specs s ON s.id = e.endpoint_id
               JOIN api_provider_connections c ON c.id = s.provider_connection_id
               JOIN access_grants g ON g.id = e.grant_id
               JOIN licenses l ON l.id = g.license_id
               LEFT JOIN LATERAL (
                 SELECT
                   t.id,
                   t.sql_template,
                   t.clickhouse_database,
                   t.clickhouse_view,
                   t.parameter_schema,
                   t.response_schema,
                   t.max_rows,
                   t.max_response_bytes,
                   t.max_execution_time_ms
                 FROM api_hosted_query_templates t
                 WHERE t.endpoint_id = s.id
                   AND t.status = 'active'
                 ORDER BY t.template_version DESC, t.updated_at DESC
                 LIMIT 1
               ) ht ON TRUE
               LEFT JOIN api_proxy_policies pp
                 ON pp.endpoint_id = s.id
                AND pp.status = 'active'
               WHERE e.grant_id = $1
                 AND s.endpoint_key = $2
                 AND s.method = $3
               LIMIT 1"#,
        )
        .bind(grant_id)
        .bind(endpoint_key)
        .bind(method.to_ascii_uppercase())
        .fetch_optional(&self.pool)
        .await
        .map_err(|_| AppLicenseError::Internal)?
        .ok_or(AppLicenseError::NotFound)?;

        let entitlement_status: String = row
            .try_get("entitlement_status")
            .map_err(|_| AppLicenseError::Internal)?;
        let endpoint_status: String = row
            .try_get("endpoint_status")
            .map_err(|_| AppLicenseError::Internal)?;
        let connection_status: String = row
            .try_get("connection_status")
            .map_err(|_| AppLicenseError::Internal)?;
        let grant_status: String = row
            .try_get("grant_status")
            .map_err(|_| AppLicenseError::Internal)?;
        let license_status: String = row
            .try_get("license_status")
            .map_err(|_| AppLicenseError::Internal)?;
        if entitlement_status != "active"
            || endpoint_status != "active"
            || connection_status != "active"
            || grant_status != "active"
            || license_status != "active"
        {
            return Err(AppLicenseError::Forbidden);
        }

        let provider_mode: String = row
            .try_get("provider_mode")
            .map_err(|_| AppLicenseError::Internal)?;
        let hosted_template_id: Option<Uuid> = row
            .try_get("hosted_template_id")
            .map_err(|_| AppLicenseError::Internal)?;
        let endpoint_hosted_template: Option<String> = row
            .try_get("hosted_query_template")
            .map_err(|_| AppLicenseError::Internal)?;
        let proxy_policy_id: Option<Uuid> = row
            .try_get("proxy_policy_id")
            .map_err(|_| AppLicenseError::Internal)?;
        if provider_mode == "hosted"
            && hosted_template_id.is_none()
            && endpoint_hosted_template
                .as_deref()
                .map(str::trim)
                .is_none_or(str::is_empty)
        {
            return Err(AppLicenseError::Unprocessable(
                "hosted template is not active".to_string(),
            ));
        }
        if provider_mode == "proxy" && proxy_policy_id.is_none() {
            return Err(AppLicenseError::Unprocessable(
                "proxy policy is not active".to_string(),
            ));
        }

        let request_schema = if provider_mode == "hosted" {
            row.try_get("hosted_parameter_schema")
                .map_err(|_| AppLicenseError::Internal)?
        } else if provider_mode == "proxy" {
            row.try_get("proxy_request_schema")
                .map_err(|_| AppLicenseError::Internal)?
        } else {
            row.try_get("request_schema")
                .map_err(|_| AppLicenseError::Internal)?
        };
        let response_schema = if provider_mode == "hosted" {
            row.try_get("hosted_response_schema")
                .map_err(|_| AppLicenseError::Internal)?
        } else if provider_mode == "proxy" {
            row.try_get("proxy_response_schema")
                .map_err(|_| AppLicenseError::Internal)?
        } else {
            row.try_get("response_schema")
                .map_err(|_| AppLicenseError::Internal)?
        };

        let entry = GatewayEntry {
            grant_id,
            entitlement_id: row
                .try_get("entitlement_id")
                .map_err(|_| AppLicenseError::Internal)?,
            endpoint_id: row
                .try_get("endpoint_id")
                .map_err(|_| AppLicenseError::Internal)?,
            endpoint_key: row
                .try_get("endpoint_key")
                .map_err(|_| AppLicenseError::Internal)?,
            provider_mode,
            charge_policy: row
                .try_get("charge_policy")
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
            public_path: row
                .try_get("public_path")
                .map_err(|_| AppLicenseError::Internal)?,
            method: row
                .try_get("method")
                .map_err(|_| AppLicenseError::Internal)?,
            request_schema,
            response_schema,
            hosted_query_template: if hosted_template_id.is_some() {
                row.try_get("hosted_sql_template")
                    .map_err(|_| AppLicenseError::Internal)?
            } else {
                row.try_get("hosted_query_template")
                    .map_err(|_| AppLicenseError::Internal)?
            },
            hosted_clickhouse_database: if hosted_template_id.is_some() {
                row.try_get("hosted_database")
                    .map_err(|_| AppLicenseError::Internal)?
            } else {
                row.try_get("hosted_clickhouse_database")
                    .map_err(|_| AppLicenseError::Internal)?
            },
            hosted_clickhouse_view: if hosted_template_id.is_some() {
                row.try_get("hosted_view")
                    .map_err(|_| AppLicenseError::Internal)?
            } else {
                row.try_get("hosted_clickhouse_view")
                    .map_err(|_| AppLicenseError::Internal)?
            },
            base_url: row
                .try_get("base_url")
                .map_err(|_| AppLicenseError::Internal)?,
            upstream_path: if proxy_policy_id.is_some() {
                row.try_get("policy_upstream_path")
                    .map_err(|_| AppLicenseError::Internal)?
            } else {
                row.try_get("upstream_path")
                    .map_err(|_| AppLicenseError::Internal)?
            },
            upstream_method: row
                .try_get("upstream_method")
                .map_err(|_| AppLicenseError::Internal)?,
            allowed_query_params: row
                .try_get("allowed_query_params")
                .map_err(|_| AppLicenseError::Internal)?,
            allowed_request_headers: row
                .try_get("allowed_request_headers")
                .map_err(|_| AppLicenseError::Internal)?,
            blocked_request_headers: row
                .try_get("blocked_request_headers")
                .map_err(|_| AppLicenseError::Internal)?,
            max_request_bytes: row
                .try_get("max_request_bytes")
                .map_err(|_| AppLicenseError::Internal)?,
            auth_type: row
                .try_get("auth_type")
                .map_err(|_| AppLicenseError::Internal)?,
            encrypted_credentials: row
                .try_get("encrypted_credentials")
                .map_err(|_| AppLicenseError::Internal)?,
            timeout_ms: if proxy_policy_id.is_some() {
                row.try_get("proxy_timeout_ms")
                    .map_err(|_| AppLicenseError::Internal)?
            } else if hosted_template_id.is_some() {
                row.try_get("hosted_max_execution_time_ms")
                    .map_err(|_| AppLicenseError::Internal)?
            } else {
                row.try_get("timeout_ms")
                    .map_err(|_| AppLicenseError::Internal)?
            },
            max_calls: row
                .try_get("max_calls")
                .map_err(|_| AppLicenseError::Internal)?,
            used_calls: row
                .try_get("used_calls")
                .map_err(|_| AppLicenseError::Internal)?,
            rate_limit_per_minute: row
                .try_get("rate_limit_per_minute")
                .map_err(|_| AppLicenseError::Internal)?,
            rate_limit_per_hour: row
                .try_get("rate_limit_per_hour")
                .map_err(|_| AppLicenseError::Internal)?,
            max_rows_per_call: row
                .try_get::<Option<i32>, _>("max_rows_per_call")
                .map_err(|_| AppLicenseError::Internal)?
                .or_else(|| {
                    row.try_get::<Option<i32>, _>("hosted_max_rows")
                        .ok()
                        .flatten()
                }),
            max_response_bytes: if proxy_policy_id.is_some() {
                row.try_get("proxy_max_response_bytes")
                    .map_err(|_| AppLicenseError::Internal)?
            } else {
                row.try_get::<Option<i64>, _>("max_response_bytes")
                    .map_err(|_| AppLicenseError::Internal)?
                    .or_else(|| {
                        row.try_get::<Option<i64>, _>("hosted_max_response_bytes")
                            .ok()
                            .flatten()
                    })
            },
            allowed_ip_cidrs: row
                .try_get("allowed_ip_cidrs")
                .map_err(|_| AppLicenseError::Internal)?,
        };

        if let Some(redis) = &self.redis {
            let _ = redis
                .set_string_ex(
                    &self.gateway_endpoint_cache_key(&entry.endpoint_key, &entry.method),
                    &entry.endpoint_id.to_string(),
                    Duration::from_secs(60),
                )
                .await;
        }

        Ok(entry)
    }

    async fn enforce_gateway_prechecks(
        &self,
        entry: &GatewayEntry,
        request_ip: Option<&str>,
    ) -> AppLicenseResult<()> {
        if let Some(c) = &entry.allowed_ip_cidrs
            && !c.is_empty()
            && !ip_allowed(request_ip, c)
        {
            return Err(AppLicenseError::Forbidden);
        }
        if let Some(limit) = entry.rate_limit_per_minute
            && limit > 0
        {
            let key = format!(
                "hermes:{}:rl:api:{}:{}:m:{}",
                self.env,
                entry.grant_id,
                entry.endpoint_id,
                current_window_string("%Y%m%d%H%M")
            );
            let current = self
                .redis_incr_with_ttl(&key, Duration::from_secs(60))
                .await?;
            if current > i64::from(limit) {
                return Err(AppLicenseError::Conflict(
                    "rate limited by minute".to_string(),
                ));
            }
        }
        if let Some(limit) = entry.rate_limit_per_hour
            && limit > 0
        {
            let key = format!(
                "hermes:{}:rl:api:{}:{}:h:{}",
                self.env,
                entry.grant_id,
                entry.endpoint_id,
                current_window_string("%Y%m%d%H")
            );
            let current = self
                .redis_incr_with_ttl(&key, Duration::from_secs(3600))
                .await?;
            if current > i64::from(limit) {
                return Err(AppLicenseError::Conflict(
                    "rate limited by hour".to_string(),
                ));
            }
        }
        Ok(())
    }

    async fn consume_api_quota_atomic(
        &self,
        grant_id: Uuid,
        entitlement_id: Uuid,
        endpoint_id: Uuid,
        max_calls: Option<i64>,
        used_calls: i64,
    ) -> AppLicenseResult<QuotaReservationDecision> {
        if max_calls.is_none() {
            return Ok(QuotaReservationDecision {
                allowed: true,
                reserved_in_db: false,
            });
        }
        let max_calls = max_calls.unwrap_or(0);
        if max_calls <= 0 {
            return Ok(QuotaReservationDecision {
                allowed: false,
                reserved_in_db: false,
            });
        }
        let key = format!(
            "hermes:{}:quota:api_call:{}:{}",
            self.env, grant_id, endpoint_id
        );
        let ttl = Duration::from_secs(24 * 60 * 60);

        if let Some(redis) = &self.redis {
            let remaining_budget = max_calls - used_calls;
            if remaining_budget <= 0 {
                return Ok(QuotaReservationDecision {
                    allowed: false,
                    reserved_in_db: false,
                });
            }
            match redis
                .reserve_quota_with_ttl(&key, ttl, remaining_budget)
                .await
            {
                Ok((allowed, _remaining)) => {
                    return Ok(QuotaReservationDecision {
                        allowed,
                        reserved_in_db: false,
                    });
                }
                Err(err) => {
                    warn!(error = ?err, "api quota redis unavailable; fallback to postgres");
                }
            }
        }

        let updated = sqlx::query(
            "UPDATE api_entitlements SET used_calls = used_calls + 1, updated_at=NOW() WHERE id=$1 AND (max_calls IS NULL OR used_calls < max_calls) RETURNING id",
        )
        .bind(entitlement_id)
        .fetch_optional(&self.pool)
        .await
        .map_err(|_| AppLicenseError::Internal)?;
        Ok(QuotaReservationDecision {
            allowed: updated.is_some(),
            reserved_in_db: updated.is_some(),
        })
    }

    async fn consume_download_quota_atomic(
        &self,
        grant_id: Uuid,
        entitlement_id: Uuid,
        max_downloads: Option<i64>,
        used_downloads: i64,
    ) -> AppLicenseResult<QuotaReservationDecision> {
        if max_downloads.is_none() {
            return Ok(QuotaReservationDecision {
                allowed: true,
                reserved_in_db: false,
            });
        }
        let max_downloads = max_downloads.unwrap_or(0);
        if max_downloads <= 0 {
            return Ok(QuotaReservationDecision {
                allowed: false,
                reserved_in_db: false,
            });
        }
        let key = format!(
            "hermes:{}:quota:download:{}:{}",
            self.env, grant_id, entitlement_id
        );
        let ttl = Duration::from_secs(24 * 60 * 60);
        if let Some(redis) = &self.redis {
            let remaining_budget = max_downloads - used_downloads;
            if remaining_budget <= 0 {
                return Ok(QuotaReservationDecision {
                    allowed: false,
                    reserved_in_db: false,
                });
            }
            match redis
                .reserve_quota_with_ttl(&key, ttl, remaining_budget)
                .await
            {
                Ok((allowed, _remaining)) => {
                    return Ok(QuotaReservationDecision {
                        allowed,
                        reserved_in_db: false,
                    });
                }
                Err(err) => {
                    warn!(error = ?err, "download quota redis unavailable; fallback to postgres");
                }
            }
        }
        let updated = sqlx::query(
            "UPDATE download_entitlements SET used_downloads = used_downloads + 1, updated_at=NOW() WHERE id=$1 AND (max_downloads IS NULL OR used_downloads < max_downloads) RETURNING id",
        )
        .bind(entitlement_id)
        .fetch_optional(&self.pool)
        .await
        .map_err(|_| AppLicenseError::Internal)?;
        Ok(QuotaReservationDecision {
            allowed: updated.is_some(),
            reserved_in_db: updated.is_some(),
        })
    }

    async fn release_download_quota_atomic(
        &self,
        grant_id: Uuid,
        entitlement_id: Uuid,
        reserved_in_db: bool,
    ) -> AppLicenseResult<()> {
        if reserved_in_db {
            sqlx::query(
                "UPDATE download_entitlements SET used_downloads = GREATEST(used_downloads - 1, 0), updated_at=NOW() WHERE id=$1",
            )
            .bind(entitlement_id)
            .execute(&self.pool)
            .await
            .map_err(|_| AppLicenseError::Internal)?;
            return Ok(());
        }
        if let Some(redis) = &self.redis {
            let key = format!(
                "hermes:{}:quota:download:{}:{}",
                self.env, grant_id, entitlement_id
            );
            if let Err(err) = redis.release_quota_floor_zero(&key).await {
                warn!(error = ?err, "download quota release on redis failed");
            }
        }
        Ok(())
    }

    async fn invoke_hosted_query(
        &self,
        entry: &GatewayEntry,
        input: &GatewayInvokeInput,
        request_id: &str,
    ) -> AppLicenseResult<(u16, Value, String, bool)> {
        let params = if input.method.eq_ignore_ascii_case("GET") {
            input.query.clone()
        } else {
            input.body.clone()
        };
        validate_json_schema(&entry.request_schema, &params)?;

        let mut sql = entry.hosted_query_template.clone().ok_or_else(|| {
            AppLicenseError::Unprocessable("hosted query template missing".to_string())
        })?;
        if let Some(view) = entry
            .hosted_clickhouse_view
            .as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty())
            && !sql.to_ascii_lowercase().contains(" from ")
        {
            sql = format!("SELECT * FROM {view} WHERE 1=1 AND ({sql})");
        }
        sql = render_sql_template(&sql, &params)?;
        if let Some(max_rows) = entry.max_rows_per_call.or(Some(1000))
            && max_rows > 0
        {
            let lowered = sql.to_ascii_lowercase();
            if !lowered.contains(" limit ") && !lowered.contains(" format ") {
                sql = format!("{sql} LIMIT {max_rows}");
            }
        }
        let timeout_ms = entry.timeout_ms.max(1000);
        let cfg = AppConfig::load().map_err(|_| AppLicenseError::Internal)?;
        let endpoint = cfg.lakehouse.clickhouse_url.trim_end_matches('/');
        let mut url = format!(
            "{endpoint}/?query={}&max_execution_time={}&max_result_rows={}&max_result_bytes={}",
            urlencoding::encode(&sql),
            timeout_ms / 1000,
            entry
                .max_rows_per_call
                .map(i64::from)
                .unwrap_or(cfg.gateway.max_rows_default),
            entry
                .max_response_bytes
                .unwrap_or(cfg.gateway.max_response_bytes_default)
        );
        if let Some(database) = entry
            .hosted_clickhouse_database
            .as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty())
        {
            url.push_str("&database=");
            url.push_str(&urlencoding::encode(database));
        }
        let client = reqwest::Client::builder()
            .no_proxy()
            .build()
            .map_err(|_| AppLicenseError::Internal)?;
        let mut req = client
            .get(url)
            .timeout(Duration::from_millis(timeout_ms as u64))
            .header("X-ClickHouse-Query-Id", request_id);
        let ch_user = cfg.lakehouse.clickhouse_user.trim();
        let ch_password_raw = cfg.lakehouse.clickhouse_password.expose_secret().trim();
        let ch_password_is_placeholder =
            ch_password_raw.starts_with("${") && ch_password_raw.ends_with('}');
        let ch_password = if ch_password_is_placeholder {
            std::env::var("CLICKHOUSE_PASSWORD")
                .ok()
                .filter(|v| !v.trim().is_empty())
                .or_else(|| Some("clickhouse".to_string()))
        } else if ch_password_raw.is_empty() {
            None
        } else {
            Some(ch_password_raw.to_string())
        };
        if !ch_user.is_empty() {
            req = req.basic_auth(ch_user.to_string(), ch_password);
        }
        let resp = req.send().await.map_err(|_| AppLicenseError::Internal)?;
        let status = resp.status().as_u16();
        let text = resp.text().await.map_err(|_| AppLicenseError::Internal)?;
        if let Some(max_bytes) = entry.max_response_bytes
            && i64::try_from(text.len()).unwrap_or(i64::MAX) > max_bytes
        {
            return Err(AppLicenseError::Unprocessable(
                "hosted response too large".to_string(),
            ));
        }
        let body = serde_json::from_str::<Value>(&text).unwrap_or_else(|_| json!({"raw": text}));
        validate_json_schema(&entry.response_schema, &body)?;
        Ok((status, body, "application/json".to_string(), true))
    }

    async fn invoke_proxy_provider(
        &self,
        entry: &GatewayEntry,
        input: &GatewayInvokeInput,
        _request_id: &str,
    ) -> AppLicenseResult<(u16, Value, String, bool)> {
        let body_or_query = if input.method.eq_ignore_ascii_case("GET") {
            input.query.clone()
        } else {
            input.body.clone()
        };
        validate_json_schema(&entry.request_schema, &body_or_query)?;
        let base = entry
            .base_url
            .clone()
            .ok_or_else(|| AppLicenseError::Unprocessable("proxy base_url missing".to_string()))?;
        let upstream_path = entry.upstream_path.clone().ok_or_else(|| {
            AppLicenseError::Unprocessable("proxy upstream_path missing".to_string())
        })?;
        let url = format!(
            "{}/{}",
            base.trim_end_matches('/'),
            upstream_path.trim_start_matches('/')
        );
        let method_raw = entry.upstream_method.as_deref().unwrap_or(&entry.method);
        let method = Method::from_str(method_raw).map_err(|_| AppLicenseError::Internal)?;
        let http_client = reqwest::Client::builder()
            .no_proxy()
            .build()
            .map_err(|_| AppLicenseError::Internal)?;
        let mut req = http_client
            .request(method, url)
            .timeout(Duration::from_millis(entry.timeout_ms.max(1000) as u64));
        if method_raw.eq_ignore_ascii_case("GET") {
            if let Some(map) = body_or_query.as_object() {
                let allowlist = entry.allowed_query_params.as_ref().and_then(|list| {
                    if list.is_empty() {
                        None
                    } else {
                        Some(
                            list.iter()
                                .map(|v| v.trim().to_ascii_lowercase())
                                .collect::<std::collections::HashSet<_>>(),
                        )
                    }
                });
                let mut query_pairs: Vec<(String, String)> = Vec::with_capacity(map.len());
                for (k, v) in map {
                    if let Some(allow) = &allowlist
                        && !allow.contains(&k.to_ascii_lowercase())
                    {
                        continue;
                    }
                    query_pairs.push((k.to_string(), json_value_to_string(v)));
                }
                req = req.query(&query_pairs);
            }
        } else {
            let encoded =
                serde_json::to_vec(&body_or_query).map_err(|_| AppLicenseError::Internal)?;
            if let Some(max_bytes) = entry.max_request_bytes
                && i64::try_from(encoded.len()).unwrap_or(i64::MAX) > max_bytes
            {
                return Err(AppLicenseError::Unprocessable(
                    "proxy request body too large".to_string(),
                ));
            }
            req = req.header("content-type", "application/json").body(encoded);
        }

        let mut blocked_headers: std::collections::HashSet<String> = [
            "host",
            "authorization",
            "proxy-authorization",
            "x-forwarded-for",
            "x-real-ip",
            "x-hermes-internal",
            "x-api-key",
        ]
        .iter()
        .map(|v| v.to_string())
        .collect();
        if let Some(blocked) = &entry.blocked_request_headers {
            for h in blocked {
                blocked_headers.insert(h.trim().to_ascii_lowercase());
            }
        }
        let allowed_headers = entry.allowed_request_headers.as_ref().and_then(|list| {
            if list.is_empty() {
                None
            } else {
                Some(
                    list.iter()
                        .map(|v| v.trim().to_ascii_lowercase())
                        .collect::<std::collections::HashSet<_>>(),
                )
            }
        });
        let mut proxy_headers = HeaderMap::new();
        for (name_raw, value_raw) in &input.request_headers {
            let lowered = name_raw.trim().to_ascii_lowercase();
            if blocked_headers.contains(&lowered) {
                continue;
            }
            if let Some(allow) = &allowed_headers
                && !allow.contains(&lowered)
            {
                continue;
            }
            if let (Ok(name), Ok(value)) = (
                HeaderName::from_bytes(lowered.as_bytes()),
                HeaderValue::from_str(value_raw),
            ) {
                proxy_headers.append(name, value);
            }
        }
        if !proxy_headers.is_empty() {
            req = req.headers(proxy_headers);
        }

        if let Some(creds) = &entry.encrypted_credentials {
            let decrypted = decrypt_provider_credentials(&self.config.token.pepper, creds)?;
            if entry.auth_type == "bearer" {
                if let Some(token) = decrypted.get("token").and_then(|v| v.as_str()) {
                    req = req.bearer_auth(token);
                }
            } else if entry.auth_type == "basic" {
                let username = decrypted
                    .get("username")
                    .and_then(|v| v.as_str())
                    .unwrap_or_default()
                    .to_string();
                let password = decrypted
                    .get("password")
                    .and_then(|v| v.as_str())
                    .unwrap_or_default()
                    .to_string();
                req = req.basic_auth(username, Some(password));
            } else if entry.auth_type == "api_key_header" {
                let header_name = decrypted
                    .get("header")
                    .and_then(|v| v.as_str())
                    .unwrap_or("X-API-Key");
                let header_value = decrypted
                    .get("value")
                    .and_then(|v| v.as_str())
                    .unwrap_or_default();
                if is_blocked_proxy_header(header_name) {
                    return Err(AppLicenseError::InvalidInput(
                        "provider auth header is blocked".to_string(),
                    ));
                }
                if let (Ok(name), Ok(value)) = (
                    HeaderName::from_bytes(header_name.as_bytes()),
                    HeaderValue::from_str(header_value),
                ) {
                    req = req.header(name, value);
                }
            }
        }

        let resp = req.send().await.map_err(|_| AppLicenseError::Internal)?;
        let status = resp.status().as_u16();
        let content_type = resp
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("application/json")
            .to_string();
        let bytes = resp.bytes().await.map_err(|_| AppLicenseError::Internal)?;
        if let Some(max_bytes) = entry.max_response_bytes
            && i64::try_from(bytes.len()).unwrap_or(i64::MAX) > max_bytes
        {
            return Err(AppLicenseError::Unprocessable(
                "proxy response too large".to_string(),
            ));
        }
        let body = serde_json::from_slice::<Value>(&bytes).unwrap_or_else(|_| {
            json!({
                "raw": String::from_utf8_lossy(&bytes).to_string()
            })
        });
        validate_json_schema(&entry.response_schema, &body)?;
        Ok((status, body, content_type, true))
    }

    async fn redis_incr_with_ttl(&self, key: &str, ttl: Duration) -> AppLicenseResult<i64> {
        if let Some(redis) = &self.redis {
            let value = redis
                .incr_with_ttl(key, ttl)
                .await
                .map_err(|_| AppLicenseError::Internal)?;
            return Ok(value);
        }
        Ok(1)
    }

    #[allow(clippy::too_many_arguments)]
    async fn insert_usage_event_in_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        event_type: &str,
        subject_type: &str,
        subject_id: Uuid,
        buyer_id: Option<Uuid>,
        seller_id: Option<Uuid>,
        asset_id: Option<Uuid>,
        grant_id: Option<Uuid>,
        usage_unit: &str,
        usage_value: i64,
        source: &str,
        request_id: Option<String>,
        payload: Value,
    ) -> AppLicenseResult<()> {
        let usage_event_id = Uuid::now_v7();
        let event_id = format!(
            "{}:{}:{}:{}",
            event_type,
            subject_type,
            subject_id,
            Uuid::now_v7()
        );
        sqlx::query(
            r#"INSERT INTO usage_events (
                 id, event_id, event_type, subject_type, subject_id, buyer_id, seller_id, asset_id, grant_id,
                 usage_unit, usage_value, source, request_id, occurred_at, payload, created_at
               ) VALUES (
                 $1,$2,$3,$4,$5,$6,$7,$8,$9,
                 $10,$11,$12,$13,NOW(),$14,NOW()
               )"#,
        )
        .bind(usage_event_id)
        .bind(event_id)
        .bind(event_type)
        .bind(subject_type)
        .bind(subject_id)
        .bind(buyer_id)
        .bind(seller_id)
        .bind(asset_id)
        .bind(grant_id)
        .bind(usage_unit)
        .bind(usage_value)
        .bind(source)
        .bind(&request_id)
        .bind(payload)
        .execute(&mut **tx)
        .await
        .map_err(|_| AppLicenseError::Internal)?;

        let provider = AppConfig::load()
            .ok()
            .map(|cfg| cfg.metering.provider.to_ascii_lowercase())
            .filter(|v| matches!(v.as_str(), "openmeter" | "lago" | "noop"))
            .unwrap_or_else(|| "noop".to_string());
        sqlx::query(
            r#"INSERT INTO metering_export_jobs (
                 id, usage_event_id, provider, status, attempts, next_retry_at, provider_event_id, failure_message, created_at, updated_at
               ) VALUES (
                 $1,$2,$3,'pending',0,NULL,NULL,NULL,NOW(),NOW()
               )
               ON CONFLICT (usage_event_id, provider) DO NOTHING"#,
        )
        .bind(Uuid::now_v7())
        .bind(usage_event_id)
        .bind(provider)
        .execute(&mut **tx)
        .await
        .map_err(|_| AppLicenseError::Internal)?;

        self.insert_outbox_in_tx(
            tx,
            "usage.recorded.v1",
            subject_type,
            Some(subject_id),
            buyer_id,
            None,
            request_id.as_deref().and_then(parse_uuid_opt),
            json!({
                "usage_event_id": usage_event_id,
                "event_type": event_type,
                "usage_unit": usage_unit,
                "usage_value": usage_value,
                "grant_id": grant_id,
                "asset_id": asset_id
            }),
        )
        .await?;

        self.insert_outbox_in_tx(
            tx,
            "metering.export.requested.v1",
            "usage_event",
            Some(usage_event_id),
            buyer_id,
            None,
            request_id.as_deref().and_then(parse_uuid_opt),
            json!({
                "usage_event_id": usage_event_id
            }),
        )
        .await?;
        Ok(())
    }

    fn generate_api_key(&self) -> String {
        let env_prefix = if self.env.contains("prod") {
            "hm_live"
        } else {
            "hm_test"
        };
        let mut prefix_bytes = [0u8; 6];
        OsRng.fill_bytes(&mut prefix_bytes);
        let prefix = Base64UrlUnpadded::encode_string(&prefix_bytes);
        let mut secret_bytes = [0u8; 24];
        OsRng.fill_bytes(&mut secret_bytes);
        let secret = Base64UrlUnpadded::encode_string(&secret_bytes);
        format!("{env_prefix}_{prefix}.{secret}")
    }

    fn generate_download_token(&self) -> String {
        let env_prefix = if self.env.contains("prod") {
            "dl_live"
        } else {
            "dl_test"
        };
        let mut bytes = [0u8; 24];
        OsRng.fill_bytes(&mut bytes);
        let body = Base64UrlUnpadded::encode_string(&bytes);
        format!("{env_prefix}_{body}")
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
            || msg.contains("uq_access_grants_idempotency")
            || msg.contains("download_tokens_token_hash_key")
            || msg.contains("uq_delivery_download_sessions_token_hash")
            || msg.contains("uq_delivery_download_sessions_idempotency_key")
            || msg.contains("api_access_keys_key_hash_key")
            || msg.contains("api_gateway_requests_request_id_key")
            || msg.contains("api_gateway_requests_idempotency_key_key")
            || msg.contains("quota_reservations_request_id_key")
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

fn current_window_string(fmt: &str) -> String {
    let now = OffsetDateTime::now_utc();
    now.format(
        &time::format_description::parse(fmt)
            .unwrap_or_else(|_| time::format_description::parse("%Y%m%d%H%M").expect("fmt")),
    )
    .unwrap_or_else(|_| "0".to_string())
}

fn object_key_filename(key: &str) -> String {
    key.rsplit('/').next().unwrap_or("download.bin").to_string()
}

fn resolve_download_range(
    range_header: Option<&str>,
    allow_range: bool,
    bytes: &[u8],
    total_bytes: i64,
) -> AppLicenseResult<DownloadRangeResolution> {
    if bytes.is_empty() || total_bytes <= 0 {
        return Ok((None, None, Vec::new(), 200, None));
    }

    let full_start = 0_i64;
    let full_end = total_bytes - 1;
    let Some(raw) = range_header.map(str::trim).filter(|v| !v.is_empty()) else {
        return Ok((Some(full_start), Some(full_end), bytes.to_vec(), 200, None));
    };

    if !allow_range {
        return Err(AppLicenseError::Unprocessable(
            "range download is not allowed".to_string(),
        ));
    }

    let value = raw
        .strip_prefix("bytes=")
        .ok_or_else(|| AppLicenseError::InvalidInput("invalid range header".to_string()))?;
    if value.contains(',') {
        return Err(AppLicenseError::InvalidInput(
            "multiple ranges are not supported".to_string(),
        ));
    }

    let (start_raw, end_raw) = value
        .split_once('-')
        .ok_or_else(|| AppLicenseError::InvalidInput("invalid range syntax".to_string()))?;
    let start_raw = start_raw.trim();
    let end_raw = end_raw.trim();

    let (start, end) = if start_raw.is_empty() {
        let suffix_len: i64 = end_raw
            .parse()
            .map_err(|_| AppLicenseError::InvalidInput("invalid range end".to_string()))?;
        if suffix_len <= 0 {
            return Err(AppLicenseError::InvalidInput(
                "range suffix must be positive".to_string(),
            ));
        }
        let start = (total_bytes - suffix_len).max(0);
        (start, full_end)
    } else {
        let start: i64 = start_raw
            .parse()
            .map_err(|_| AppLicenseError::InvalidInput("invalid range start".to_string()))?;
        let end = if end_raw.is_empty() {
            full_end
        } else {
            end_raw
                .parse()
                .map_err(|_| AppLicenseError::InvalidInput("invalid range end".to_string()))?
        };
        (start, end)
    };

    if start < 0 || end < 0 || start > end || start >= total_bytes {
        return Err(AppLicenseError::Unprocessable(
            "range is outside of object size".to_string(),
        ));
    }
    let end = end.min(full_end);
    let start_usize = usize::try_from(start).map_err(|_| AppLicenseError::Internal)?;
    let end_usize = usize::try_from(end).map_err(|_| AppLicenseError::Internal)?;
    let body = bytes
        .get(start_usize..=end_usize)
        .ok_or(AppLicenseError::Internal)?
        .to_vec();
    let content_range = format!("bytes {start}-{end}/{total_bytes}");

    Ok((Some(start), Some(end), body, 206, Some(content_range)))
}

fn ip_allowed(request_ip: Option<&str>, cidrs: &[String]) -> bool {
    let Some(raw_ip) = request_ip else {
        return false;
    };
    let Ok(ip) = IpAddr::from_str(raw_ip) else {
        return false;
    };
    cidrs.iter().any(|c| {
        IpNet::from_str(c)
            .map(|net| net.contains(&ip))
            .unwrap_or(false)
    })
}

fn validate_json_schema(schema: &Value, instance: &Value) -> AppLicenseResult<()> {
    if schema == &json!({}) {
        return Ok(());
    }
    let compiled = JSONSchema::compile(schema)
        .map_err(|e| AppLicenseError::InvalidInput(format!("invalid endpoint schema: {e}")))?;
    if let Err(errors) = compiled.validate(instance) {
        let mut reasons: Vec<String> = Vec::new();
        for err in errors.take(3) {
            reasons.push(err.to_string());
        }
        return Err(AppLicenseError::InvalidInput(format!(
            "schema validation failed: {}",
            reasons.join("; ")
        )));
    }
    Ok(())
}

fn render_sql_template(template: &str, params: &Value) -> AppLicenseResult<String> {
    let mut sql = template.to_string();
    let map = params.as_object().ok_or_else(|| {
        AppLicenseError::InvalidInput("query/body must be JSON object".to_string())
    })?;
    for (k, v) in map {
        let literal = sql_literal(v);
        sql = sql.replace(&format!("{{{k}}}"), &literal);
        sql = sql.replace(&format!("{{{{{k}}}}}"), &literal);
    }
    if sql.contains('{') || sql.contains("{{") {
        return Err(AppLicenseError::InvalidInput(
            "missing required query template params".to_string(),
        ));
    }
    Ok(sql)
}

fn sql_literal(v: &Value) -> String {
    match v {
        Value::Null => "NULL".to_string(),
        Value::Bool(b) => {
            if *b {
                "1".to_string()
            } else {
                "0".to_string()
            }
        }
        Value::Number(n) => n.to_string(),
        Value::String(s) => format!("'{}'", s.replace('\'', "''")),
        Value::Array(_) | Value::Object(_) => {
            let raw = serde_json::to_string(v).unwrap_or_else(|_| "{}".to_string());
            format!("'{}'", raw.replace('\'', "''"))
        }
    }
}

fn json_value_to_string(v: &Value) -> String {
    match v {
        Value::Null => String::new(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        Value::String(s) => s.clone(),
        _ => serde_json::to_string(v).unwrap_or_default(),
    }
}

fn json_at_path<'a>(root: &'a Value, path: &[&str]) -> Option<&'a Value> {
    path.iter().try_fold(root, |curr, key| curr.get(*key))
}

fn json_i32_opt(root: &Value, path: &[&str]) -> Option<i32> {
    json_at_path(root, path)
        .and_then(Value::as_i64)
        .and_then(|v| i32::try_from(v).ok())
}

fn json_bool_opt(root: &Value, path: &[&str]) -> Option<bool> {
    json_at_path(root, path).and_then(Value::as_bool)
}

fn json_string_opt(root: &Value, path: &[&str]) -> Option<String> {
    json_at_path(root, path)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(ToOwned::to_owned)
}

fn json_string_array_opt(root: &Value, path: &[&str]) -> Option<Vec<String>> {
    let arr = json_at_path(root, path)?.as_array()?;
    let out: Vec<String> = arr
        .iter()
        .filter_map(Value::as_str)
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(ToOwned::to_owned)
        .collect();
    if out.is_empty() { None } else { Some(out) }
}

fn is_blocked_proxy_header(name: &str) -> bool {
    matches!(
        name.trim().to_ascii_lowercase().as_str(),
        "host"
            | "authorization"
            | "proxy-authorization"
            | "x-forwarded-for"
            | "x-real-ip"
            | "x-hermes-internal"
    )
}

fn hash_json_value(v: &Value) -> String {
    let canonical = serde_json::to_vec(v).unwrap_or_default();
    format!("{:x}", Sha256::digest(canonical))
}

fn encrypt_provider_credentials(pepper: &SecretString, plain: &Value) -> AppLicenseResult<Value> {
    let key_bytes = Sha256::digest(pepper.expose_secret().as_bytes());
    let cipher = Aes256Gcm::new_from_slice(&key_bytes).map_err(|_| AppLicenseError::Internal)?;
    let mut nonce_bytes = [0u8; 12];
    OsRng.fill_bytes(&mut nonce_bytes);
    let nonce = Nonce::from(nonce_bytes);
    let plain_bytes = serde_json::to_vec(plain).map_err(|_| AppLicenseError::Internal)?;
    let data = cipher
        .encrypt(&nonce, plain_bytes.as_ref())
        .map_err(|_| AppLicenseError::Internal)?;
    Ok(json!({
        "nonce": Base64UrlUnpadded::encode_string(&nonce_bytes),
        "data": Base64UrlUnpadded::encode_string(&data)
    }))
}

fn decrypt_provider_credentials(
    pepper: &SecretString,
    encrypted: &Value,
) -> AppLicenseResult<Value> {
    let nonce_b64 = encrypted
        .get("nonce")
        .and_then(|v| v.as_str())
        .ok_or(AppLicenseError::Internal)?;
    let data_b64 = encrypted
        .get("data")
        .and_then(|v| v.as_str())
        .ok_or(AppLicenseError::Internal)?;
    let key_bytes = Sha256::digest(pepper.expose_secret().as_bytes());
    let cipher = Aes256Gcm::new_from_slice(&key_bytes).map_err(|_| AppLicenseError::Internal)?;
    let nonce_bytes =
        Base64UrlUnpadded::decode_vec(nonce_b64).map_err(|_| AppLicenseError::Internal)?;
    let data_bytes =
        Base64UrlUnpadded::decode_vec(data_b64).map_err(|_| AppLicenseError::Internal)?;
    let nonce_arr: [u8; 12] = nonce_bytes
        .as_slice()
        .try_into()
        .map_err(|_| AppLicenseError::Internal)?;
    let nonce = Nonce::from(nonce_arr);
    let plain = cipher
        .decrypt(&nonce, data_bytes.as_ref())
        .map_err(|_| AppLicenseError::Internal)?;
    serde_json::from_slice(&plain).map_err(|_| AppLicenseError::Internal)
}

async fn fetch_object_bytes(bucket: &str, key: &str) -> AppLicenseResult<(String, Vec<u8>)> {
    let cfg = AppConfig::load().map_err(|_| AppLicenseError::Internal)?;
    let creds = Credentials::new(
        cfg.storage.s3.access_key.clone(),
        cfg.storage.s3.secret_key.expose_secret().to_string(),
        None,
        None,
        "hermes-access",
    );
    let proxy_config = resolve_s3_proxy_config(&cfg);
    let http_client =
        SmithyHttpClientBuilder::new().build_with_connector_fn(move |_settings, _runtime| {
            SmithyConnector::builder()
                .proxy_config(proxy_config.clone())
                .tls_provider(tls::Provider::Rustls(
                    tls::rustls_provider::CryptoMode::AwsLc,
                ))
                .build()
        });
    let mut builder = S3ConfigBuilder::new()
        .region(Region::new(cfg.storage.s3.region.clone()))
        .credentials_provider(creds)
        .force_path_style(cfg.storage.s3.force_path_style)
        .http_client(http_client)
        .behavior_version_latest();
    if cfg.storage.s3.endpoint.starts_with("http") {
        builder = builder.endpoint_url(cfg.storage.s3.endpoint.clone());
    }
    let client = S3Client::from_conf(builder.build());
    let resp = client
        .get_object()
        .bucket(bucket)
        .key(key)
        .send()
        .await
        .map_err(|err| {
            error!(
                bucket,
                key,
                endpoint = %cfg.storage.s3.endpoint,
                error = %err,
                "download get_object failed"
            );
            AppLicenseError::Internal
        })?;
    let content_type = resp
        .content_type
        .unwrap_or_else(|| "application/octet-stream".to_string());
    let bytes = resp
        .body
        .collect()
        .await
        .map_err(|_| AppLicenseError::Internal)?
        .into_bytes()
        .to_vec();
    Ok((content_type, bytes))
}

fn is_localish_host(host: &str) -> bool {
    let trimmed = host.trim().to_ascii_lowercase();
    trimmed == "localhost"
        || trimmed == "127.0.0.1"
        || trimmed == "::1"
        || trimmed.starts_with("127.")
        || trimmed == "dtp-minio"
        || trimmed == "minio"
}

fn endpoint_host(endpoint: &str) -> Option<String> {
    Url::parse(endpoint)
        .ok()
        .and_then(|url| url.host_str().map(|s| s.to_string()))
}

fn resolve_s3_proxy_config(cfg: &AppConfig) -> ProxyConfig {
    let mode = &cfg.storage.s3.network.proxy_mode;
    let endpoint = &cfg.storage.s3.endpoint;
    let no_proxy = cfg.storage.s3.network.no_proxy.join(",");

    match mode {
        S3ProxyMode::Direct => ProxyConfig::disabled(),
        S3ProxyMode::Inherit => ProxyConfig::from_env(),
        S3ProxyMode::Auto => {
            if endpoint_host(endpoint)
                .as_deref()
                .is_some_and(is_localish_host)
            {
                ProxyConfig::disabled()
            } else {
                ProxyConfig::from_env()
            }
        }
        S3ProxyMode::Custom => {
            let raw_proxy = cfg
                .storage
                .s3
                .network
                .proxy_url
                .as_deref()
                .unwrap_or_default()
                .trim();
            let maybe_proxy = if endpoint.starts_with("https://") {
                ProxyConfig::https(raw_proxy)
            } else {
                ProxyConfig::http(raw_proxy)
            };
            match maybe_proxy {
                Ok(proxy) => {
                    if no_proxy.trim().is_empty() {
                        proxy
                    } else {
                        proxy.no_proxy(no_proxy)
                    }
                }
                Err(_) => ProxyConfig::disabled(),
            }
        }
    }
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
        "pending" => Ok(LicenseStatus::Pending),
        "pending_issue" => Ok(LicenseStatus::PendingIssue),
        "active" => Ok(LicenseStatus::Active),
        "suspended" => Ok(LicenseStatus::Suspended),
        "revoked" => Ok(LicenseStatus::Revoked),
        "expired" => Ok(LicenseStatus::Expired),
        "cancelled" => Ok(LicenseStatus::Cancelled),
        "exhausted" => Ok(LicenseStatus::Exhausted),
        _ => Err(AppLicenseError::Internal),
    }
}

fn parse_grant_status(raw: &str) -> AppLicenseResult<AccessGrantStatus> {
    match raw {
        "active" => Ok(AccessGrantStatus::Active),
        "suspended" => Ok(AccessGrantStatus::Suspended),
        "revoked" => Ok(AccessGrantStatus::Revoked),
        "expired" => Ok(AccessGrantStatus::Expired),
        "exhausted" => Ok(AccessGrantStatus::Exhausted),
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

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{
        ip_allowed, is_blocked_proxy_header, render_sql_template, resolve_download_range,
        validate_json_schema,
    };

    #[test]
    fn ip_cidr_match_works() {
        let cidrs = vec!["10.0.0.0/24".to_string(), "192.168.1.0/24".to_string()];
        assert!(ip_allowed(Some("10.0.0.7"), &cidrs));
        assert!(ip_allowed(Some("192.168.1.99"), &cidrs));
        assert!(!ip_allowed(Some("172.16.0.1"), &cidrs));
        assert!(!ip_allowed(None, &cidrs));
        assert!(!ip_allowed(Some("bad-ip"), &cidrs));
    }

    #[test]
    fn json_schema_validation_works() {
        let schema = json!({
          "type":"object",
          "required":["id","name"],
          "properties":{
            "id":{"type":"integer"},
            "name":{"type":"string"}
          }
        });
        assert!(validate_json_schema(&schema, &json!({"id":1,"name":"ok"})).is_ok());
        assert!(validate_json_schema(&schema, &json!({"id":"1","name":"ok"})).is_err());
        assert!(validate_json_schema(&schema, &json!({"id":1})).is_err());
    }

    #[test]
    fn sql_template_render_and_escape_works() {
        let sql = render_sql_template(
            "SELECT * FROM t WHERE user_id = {user_id} AND name = {name}",
            &json!({
              "user_id": 42,
              "name": "o'hara"
            }),
        )
        .expect("template should render");
        assert!(sql.contains("user_id = 42"));
        assert!(sql.contains("name = 'o''hara'"));
    }

    #[test]
    fn sql_template_missing_param_rejected() {
        let out = render_sql_template("SELECT {a}, {b}", &json!({"a":1}));
        assert!(out.is_err());
    }

    #[test]
    fn download_range_parse_works() {
        let data = b"0123456789";
        let (start, end, bytes, status, content_range) =
            resolve_download_range(Some("bytes=2-5"), true, data, 10).expect("range parse");
        assert_eq!(start, Some(2));
        assert_eq!(end, Some(5));
        assert_eq!(bytes, b"2345");
        assert_eq!(status, 206);
        assert_eq!(content_range.as_deref(), Some("bytes 2-5/10"));
    }

    #[test]
    fn proxy_blocked_header_match_works() {
        assert!(is_blocked_proxy_header("Authorization"));
        assert!(is_blocked_proxy_header("x-forwarded-for"));
        assert!(!is_blocked_proxy_header("x-request-id"));
    }
}
