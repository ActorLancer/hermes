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
use infra_persistence::entities_gen as ents;
use infra_persistence::entities_gen::sea_orm_active_enums::{
    AccessGrantStatus as DbAccessGrantStatus, LicenseStatus as DbLicenseStatus,
};
use infra_redis::RedisState;
use ipnet::IpNet;
use jsonschema::JSONSchema;
use rand_core::{OsRng, RngCore};
use reqwest::{
    Method, Url,
    header::{HeaderMap, HeaderName, HeaderValue},
};
use sea_orm::{
    ActiveModelTrait, ActiveValue::Set, ColumnTrait, DatabaseConnection, EntityTrait, QueryFilter,
    QueryOrder, QuerySelect, TransactionTrait,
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
pub struct ApiCallAccessLogSummary {
    pub id: Uuid,
    pub request_id: String,
    pub gateway_request_id: Option<Uuid>,
    pub grant_id: Uuid,
    pub entitlement_id: Uuid,
    pub endpoint_id: Uuid,
    pub buyer_id: Uuid,
    pub seller_id: Uuid,
    pub asset_id: Uuid,
    pub provider_mode: String,
    pub method: String,
    pub path: String,
    pub status: String,
    pub http_status: Option<i32>,
    pub provider_http_status: Option<i32>,
    pub charged: bool,
    pub charge_units: i64,
    pub rows_returned: Option<i64>,
    pub bytes_returned: Option<i64>,
    pub latency_ms: Option<i64>,
    pub provider_latency_ms: Option<i64>,
    pub deny_reason: Option<String>,
    pub failure_code: Option<String>,
    pub failure_message: Option<String>,
    pub trace_id: Option<String>,
    pub created_at: OffsetDateTime,
    pub completed_at: Option<OffsetDateTime>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct UsageEventSummary {
    pub id: Uuid,
    pub event_id: String,
    pub event_type: String,
    pub subject_type: String,
    pub subject_id: Uuid,
    pub buyer_id: Option<Uuid>,
    pub seller_id: Option<Uuid>,
    pub asset_id: Option<Uuid>,
    pub grant_id: Option<Uuid>,
    pub usage_unit: String,
    pub usage_value: i64,
    pub source: String,
    pub request_id: Option<String>,
    pub occurred_at: OffsetDateTime,
    pub payload: Value,
    pub exported_to_metering: bool,
    pub exported_at: Option<OffsetDateTime>,
    pub created_at: OffsetDateTime,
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
    pub method: String,
    pub request_schema: Value,
    pub response_schema: Value,
    pub hosted_query_template: Option<String>,
    pub hosted_clickhouse_database: Option<String>,
    pub hosted_clickhouse_view: Option<String>,
    pub upstream_path: Option<String>,
    pub allowed_query_params: Option<Vec<String>>,
    pub allowed_headers: Option<Vec<String>>,
    pub blocked_headers: Option<Vec<String>>,
    pub timeout_ms: Option<i32>,
    pub max_request_bytes: Option<i64>,
    pub max_rows_default: Option<i32>,
    pub max_response_bytes_default: Option<i64>,
    pub retry_policy: Option<Value>,
    pub circuit_breaker_policy: Option<Value>,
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
    pub method: String,
    pub active_template_id: Option<Uuid>,
    pub active_template_version: Option<i32>,
    pub active_policy_id: Option<Uuid>,
    pub active_policy_version: Option<i32>,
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
    proxy_policy_version: Option<i32>,
    upstream_path: Option<String>,
    upstream_method: Option<String>,
    allowed_query_params: Option<Vec<String>>,
    allowed_request_headers: Option<Vec<String>>,
    blocked_request_headers: Option<Vec<String>>,
    max_request_bytes: Option<i64>,
    retry_policy: Option<Value>,
    circuit_breaker_policy: Option<Value>,
    auth_type: String,
    encrypted_credentials: Option<Value>,
    timeout_ms: i32,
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

#[derive(Clone)]
pub struct LicenseService {
    pub pool: PgPool,
    pub orm: DatabaseConnection,
    pub redis: Option<RedisState>,
    pub env: String,
    pub config: LicenseConfig,
}

include!("service/service_new.rs");
include!("service/service_license_core.rs");
include!("service/service_delivery.rs");
include!("service/service_gateway.rs");
include!("service/service_shared.rs");
