use secrecy::SecretString;
use serde::Deserialize;
use std::collections::HashMap;
use std::net::IpAddr;

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AppEnv {
    Local,       // 本地开发
    Development, // 开发服务器
    Test,        // 测试环境
    Staging,     // 预发布环境
    Production,  // 生产环境
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
pub struct AppMetaConfig {
    pub app_name: String,
    pub app_version: String,
    pub app_env: AppEnv,
    pub tz: String,
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
pub struct HttpConfig {
    pub host: IpAddr,
    pub port: u16,
    pub frontend_base_url: String,
    pub cors_allowed_origins: Vec<String>,
    pub trusted_proxy_cidrs: Vec<String>,
    pub openapi_auto_export: bool,
    pub openapi_output_dir: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct DatabaseConfig {
    pub url: SecretString,
    pub max_connections: u32,
    pub min_connections: u32,
    pub connect_timeout_secs: u64,
    pub acquire_timeout_secs: u64,
    pub idle_timeout_secs: u64,
    pub max_lifetime_secs: u64,
    pub sql_logging: bool,
    pub auto_migrate: bool,
    pub enable_sqlx_pool: bool,
    pub sqlx_max_connections: u32,
}

#[derive(Debug, Clone, Deserialize)]
pub struct RedisConfig {
    pub enabled: bool,
    pub url: SecretString,
    pub max_connections: usize,
    pub connect_timeout_secs: u64,
    pub command_timeout_secs: u64,
    pub pool_timeout_secs: u64,
    pub key_prefix: String,
    pub cleanup_patterns: Vec<String>,
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
pub struct CatalogCacheConfig {
    pub product_detail_ttl_seconds: u64,
    pub search_ttl_seconds: u64,
    pub facets_ttl_seconds: u64,
    pub categories_ttl_seconds: u64,
    pub tags_ttl_seconds: u64,
    pub seller_ttl_seconds: u64,
    pub trending_ttl_seconds: u64,
}

#[derive(Debug, Clone, Deserialize)]
pub struct CatalogSearchRelevanceWeightsConfig {
    pub text: f64,
    pub trust: f64,
    pub freshness: f64,
    pub popularity: f64,
}

impl Default for CatalogSearchRelevanceWeightsConfig {
    fn default() -> Self {
        Self {
            text: 0.55,
            trust: 0.20,
            freshness: 0.15,
            popularity: 0.10,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct CatalogSearchFreshnessConfig {
    pub default_half_life_hours: u64,
    pub min_half_life_hours: u64,
    pub max_half_life_hours: u64,
    pub half_life_by_update_frequency: HashMap<String, u64>,
}

impl Default for CatalogSearchFreshnessConfig {
    fn default() -> Self {
        let mut by_frequency = HashMap::new();
        by_frequency.insert("realtime".to_string(), 6);
        by_frequency.insert("hourly".to_string(), 12);
        by_frequency.insert("daily".to_string(), 48);
        by_frequency.insert("weekly".to_string(), 168);
        by_frequency.insert("monthly".to_string(), 720);
        by_frequency.insert("quarterly".to_string(), 2160);
        by_frequency.insert("yearly".to_string(), 8760);
        by_frequency.insert("on_demand".to_string(), 336);
        Self {
            default_half_life_hours: 168,
            min_half_life_hours: 1,
            max_half_life_hours: 8760,
            half_life_by_update_frequency: by_frequency,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct CatalogSearchConfig {
    pub provider: String,
    pub postgres_language: String,
    pub trigram_threshold: f64,
    pub meilisearch_endpoint: String,
    pub meilisearch_master_key: SecretString,
    #[serde(default)]
    pub relevance_weights: CatalogSearchRelevanceWeightsConfig,
    #[serde(default)]
    pub freshness: CatalogSearchFreshnessConfig,
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
pub struct CatalogIndexerConfig {
    pub enabled: bool,
    pub lock_seconds: u64,
    pub worker_id_prefix: String,
    pub max_attempts: u64,
    pub batch_size: u64,
}

#[derive(Debug, Clone, Deserialize)]
pub struct CatalogConfig {
    pub default_page_size: u64,
    pub max_page_size: u64,
    pub enable_impressions: bool,
    pub enable_click_tracking: bool,
    pub metrics_realtime_update_enabled: bool,
    pub indexer: CatalogIndexerConfig,
    pub cache: CatalogCacheConfig,
    pub search: CatalogSearchConfig,
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
pub struct NatsConfig {
    pub url: String,
    pub host_port: u16,
    pub monitor_host_port: u16,
    pub environment: String,
    pub stream_events: String,
    pub stream_dlq: String,
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
pub struct OutboxRelayConfig {
    pub enabled: bool,
    pub batch_size: u64,
    pub poll_interval_ms: u64,
    pub worker_id: String,
    pub max_attempts: u64,
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
pub struct WorkerConfig {
    pub enabled: bool,
    pub consumer: String,
    pub concurrency: u64,
    pub batch_size: u64,
    pub health_enabled: bool,
    pub health_addr: String,
    pub auto_start_in_serve: bool,
    pub maintenance: WorkerMaintenanceConfig,
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
pub struct WorkerMaintenanceTaskConfig {
    pub enabled: bool,
    pub interval_ms: u64,
    pub batch_size: u64,
    pub iteration_timeout_ms: u64,
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
pub struct WorkerMaintenanceConfig {
    pub enabled: bool,
    pub order_timeout: WorkerMaintenanceTaskConfig,
    pub payment_reconcile: WorkerMaintenanceTaskConfig,
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
pub struct DlqWatcherConfig {
    pub enabled: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum S3ProxyMode {
    Auto,
    Inherit,
    Direct,
    Custom,
}

#[derive(Debug, Clone, Deserialize)]
pub struct S3NetworkConfig {
    pub proxy_mode: S3ProxyMode,
    pub proxy_url: Option<String>,
    pub no_proxy: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct S3RetryConfig {
    pub head_max_attempts: u32,
    pub head_base_delay_ms: u64,
    pub head_max_delay_ms: u64,
    pub head_jitter: bool,
}

#[derive(Debug, Clone, Deserialize)]
pub struct S3Config {
    pub endpoint: String,
    pub region: String,
    pub access_key: String,
    pub secret_key: SecretString,
    pub force_path_style: bool,
    pub bucket_data_assets: String,
    pub bucket_samples: String,
    pub bucket_quality_reports: String,
    pub bucket_exports: String,
    pub network: S3NetworkConfig,
    pub retry: S3RetryConfig,
}

#[derive(Debug, Clone, Deserialize)]
pub struct StorageConfig {
    pub minio_root_user: String,
    pub minio_root_password: SecretString,
    pub minio_api_host_port: u16,
    pub minio_console_host_port: u16,
    pub s3: S3Config,
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
pub struct ChainAnchorRetryConfig {
    pub max_attempts: u64,
    pub initial_backoff_seconds: u64,
    pub max_backoff_seconds: u64,
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
pub struct ChainWalletRefConfig {
    pub address: String,
    pub private_key_env: String,
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
pub struct ChainWalletsConfig {
    pub anchor: ChainWalletRefConfig,
    pub deployer: ChainWalletRefConfig,
    pub automation: ChainWalletRefConfig,
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
pub struct ChainNetworkConfig {
    pub chain_id: u64,
    pub rpc_url: String,
    pub explorer_base_url: String,
    pub finality_confirmations: u64,
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
pub struct ChainSaltManagerConfig {
    pub enabled: bool,
    pub root_key_env: String,
    pub asset_salt_env: String,
    pub version_salt_env: String,
    pub quality_salt_env: String,
    pub license_salt_env: String,
    pub grant_salt_env: String,
    pub delivery_salt_env: String,
    pub usage_salt_env: String,
    pub audit_salt_env: String,
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
pub struct ChainCanonicalPolicyConfig {
    pub volatile_fields: Vec<String>,
    pub sensitive_fields: Vec<String>,
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
pub struct ChainAnchorConfig {
    pub enabled: bool,
    pub register_in_worker_main: bool,
    pub default_network: String,
    pub worker_id_prefix: String,
    pub poll_interval_ms: u64,
    pub job_lock_seconds: u64,
    pub receipt_poll_interval_seconds: u64,
    pub receipt_timeout_seconds: u64,
    pub finality_confirmations: u64,
    pub retry: ChainAnchorRetryConfig,
    pub wallets: ChainWalletsConfig,
    pub networks: HashMap<String, ChainNetworkConfig>,
    pub salt_manager: ChainSaltManagerConfig,
    pub canonical_policy: ChainCanonicalPolicyConfig,
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
pub struct ChainContractsConfig {
    pub registry: String,
    pub data_asset_certificate: String,
    pub data_version_registry: String,
    pub quality_profile_registry: String,
    pub license_proof_registry: String,
    pub access_grant_proof_registry: String,
    pub delivery_proof_registry: String,
    pub usage_merkle_anchor: String,
    pub contract_automation_executor: String,
    pub dispute_evidence_registry: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct SecurityConfig {
    pub jwt_access_token_ttl_seconds: u64,
    pub jwt_refresh_token_ttl_seconds: u64,
    pub jwt_secret: SecretString,
    pub password_pepper: SecretString,
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
pub struct AuthRateLimitConfig {
    pub login_fail_max_attempts: u64,
    pub login_fail_window_seconds: u64,
    pub email_code_send_interval_seconds: u64,
    pub email_code_daily_limit: u64,
    pub captcha_max_attempts: u64,
}

#[derive(Debug, Clone, Deserialize)]
pub struct AuthConfig {
    pub issuer: String,
    pub audience: String,
    pub access_token_ttl_seconds: u64,
    pub refresh_token_ttl_seconds: u64,
    pub login_challenge_ttl_seconds: u64,
    pub email_code_ttl_seconds: u64,
    pub email_code_length: u8,
    pub email_code_max_attempts: u64,
    pub password_min_length: u64,
    pub password_max_length: u64,
    pub password_argon2_memory_cost_kib: u32,
    pub password_argon2_time_cost: u32,
    pub password_argon2_parallelism: u32,
    pub refresh_token_bytes: usize,
    pub hmac_secret: SecretString,
    pub jwt_secret: SecretString,
    pub access_token_blacklist_enabled: bool,
    pub bootstrap_admin_username: String,
    pub bootstrap_admin_email: String,
    pub bootstrap_admin_display_name: String,
    pub bootstrap_admin_password: SecretString,
    pub rate_limit: AuthRateLimitConfig,
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum MailSecurity {
    Smtp,
    Smtps,
    Starttls,
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum MailChannel {
    Mailpit,
    ExternalSmtp,
}

#[derive(Debug, Clone, Deserialize)]
pub struct MailpitConfig {
    pub smtp_host: String,
    pub smtp_port: u16,
    pub smtp_security: MailSecurity,
    pub smtp_username: String,
    pub smtp_password: SecretString,
    pub from_email: String,
    pub from_name: String,
    pub http_base_url: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ExternalSmtpConfig {
    pub provider: String,
    pub host: String,
    pub port: u16,
    pub security: MailSecurity,
    pub username: String,
    pub password: SecretString,
    pub from_email: String,
    pub from_name: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct MailConfig {
    pub channel: MailChannel,
    pub template_dir: String,
    pub timeout_seconds: u64,
    pub mailpit: MailpitConfig,
    pub external_smtp: ExternalSmtpConfig,
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum CaptchaImageFormat {
    Base64,
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
pub struct CaptchaConfig {
    pub enabled: bool,
    pub length: usize,
    pub width: usize,
    pub height: usize,
    pub ttl_seconds: u64,
    pub max_attempts: u64,
    pub complexity: u8,
    pub image_format: CaptchaImageFormat,
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
pub struct AuthzConfig {
    pub cache_enabled: bool,
    pub cache_user_roles_ttl_seconds: u64,
    pub cache_user_permissions_ttl_seconds: u64,
    pub cache_resource_grants_ttl_seconds: u64,
    // In-process decision cache switch used by DefaultAuthorizationService.
    pub decision_cache_enabled: bool,
    // TTL (seconds) for in-process decision cache entries.
    pub decision_cache_ttl_seconds: u64,
    pub audit_deny_enabled: bool,
    pub audit_admin_action_enabled: bool,
}

#[derive(Debug, Clone, Deserialize)]
pub struct PaymentConfig {
    pub default_provider: String,
    pub order_ttl_minutes: u64,
    pub payment_ttl_minutes: u64,
    pub currency: String,
    pub enable_outbox: bool,
    pub enable_audit_log: bool,
    pub mock: MockPaymentConfig,
}

#[derive(Debug, Clone, Deserialize)]
pub struct MockPaymentConfig {
    pub enabled: bool,
    pub method: String,
    pub auto_confirm: bool,
    pub require_sufficient_balance: bool,
    pub allow_negative_balance: bool,
    pub buyer_default_balance: String,
    pub seller_default_balance: String,
    pub admin_default_balance: String,
    pub platform_fee_rate: String,
    pub create_wallet_on_register: bool,
}

#[derive(Debug, Clone, Deserialize)]
pub struct LicenseTokenConfig {
    pub prefix: String,
    pub pepper: SecretString,
    pub hash_algorithm: String,
    pub default_ttl_days: i64,
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
pub struct LicenseChainConfig {
    pub enabled: bool,
}

#[derive(Debug, Clone, Deserialize)]
pub struct LicenseConfig {
    pub enabled: bool,
    pub issue_on_order_paid: bool,
    pub token_enabled: bool,
    pub expiring_notice_days: i64,
    pub chain: LicenseChainConfig,
    pub token: LicenseTokenConfig,
}

#[derive(Debug, Clone, Deserialize)]
pub struct DeliveryConfig {
    pub broker_streaming_default: bool,
    pub default_download_token_ttl_seconds: i64,
    pub default_presign_ttl_seconds: i64,
    pub token_replay_guard_ttl_seconds: i64,
    pub session_lease_ttl_seconds: i64,
    pub quota_reservation_ttl_seconds: i64,
}

#[derive(Debug, Clone, Deserialize)]
pub struct GatewayApisixConfig {
    pub sync_enabled: bool,
    pub admin_url: String,
    pub admin_key: SecretString,
    pub upstream_url: String,
    pub timeout_ms: u64,
}

#[derive(Debug, Clone, Deserialize)]
pub struct GatewayConfig {
    pub enabled: bool,
    pub provider_timeout_ms_default: i64,
    pub max_response_bytes_default: i64,
    pub max_rows_default: i64,
    pub request_id_header_name: String,
    pub idempotency_header_name: String,
    pub quota_reconcile_interval_ms: u64,
    pub apisix: GatewayApisixConfig,
}

#[derive(Debug, Clone, Deserialize)]
pub struct MeteringOpenMeterConfig {
    pub exporter_enabled: bool,
    pub endpoint: String,
    pub api_token: SecretString,
    pub source: String,
    pub timeout_ms: u64,
}

#[derive(Debug, Clone, Deserialize)]
pub struct MeteringConfig {
    pub enabled: bool,
    pub provider: String,
    pub export_batch_size: u64,
    pub export_interval_ms: u64,
    pub openmeter: MeteringOpenMeterConfig,
}

#[derive(Debug, Clone, Deserialize)]
pub struct LakehouseConfig {
    pub enabled: bool,
    pub lakekeeper_catalog_url: String,
    pub lakekeeper_management_url: String,
    pub warehouse_name: String,
    pub catalog_name: String,
    pub clickhouse_url: String,
    pub clickhouse_user: String,
    pub clickhouse_password: SecretString,
    pub clickhouse_database: String,
    pub clickhouse_http_host_port: u16,
    pub clickhouse_native_host_port: u16,
    pub raw_bucket: String,
    pub lakehouse_bucket: String,
    pub staging_bucket: String,
    pub export_bucket: String,
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PiiMode {
    MarkOnly,
    MaskPreview,
    BlockHighRisk,
}

#[derive(Debug, Clone, Deserialize)]
pub struct PiiConfig {
    pub enabled: bool,
    pub provider: String,
    pub mode: PiiMode,
    pub analyzer_url: String,
    pub anonymizer_url: String,
    pub language: String,
    pub min_confidence: f64,
    pub supported_entities: Vec<String>,
    pub high_risk_entities: Vec<String>,
}
