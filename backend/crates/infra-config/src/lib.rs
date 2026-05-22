pub mod errors;
mod logging;
mod submodels;
mod validator;

use std::{
    env, fs,
    io::ErrorKind,
    path::{Path, PathBuf},
};

use config::{Config, ConfigBuilder, Environment, File};
use ipnet::IpNet;
use secrecy::{ExposeSecret, SecretString};
use serde::Deserialize;

use crate::errors::ConfigError;
pub use logging::*;
pub use submodels::*;
use validator::{require_non_empty, require_port, require_positive_u64};

#[derive(Debug, Clone, Deserialize)]
pub struct AppConfig {
    pub app: AppMetaConfig,
    pub http: HttpConfig,
    pub database: DatabaseConfig,
    pub redis: RedisConfig,
    pub auth: AuthConfig,
    pub mail: MailConfig,
    pub captcha: CaptchaConfig,
    pub authz: AuthzConfig,
    pub catalog: CatalogConfig,
    pub payment: PaymentConfig,
    pub license: LicenseConfig,
    pub delivery: DeliveryConfig,
    pub gateway: GatewayConfig,
    pub metering: MeteringConfig,
    pub pii: PiiConfig,
    pub lakehouse: LakehouseConfig,
    pub nats: NatsConfig,
    pub outbox_relay: OutboxRelayConfig,
    pub worker: WorkerConfig,
    pub dlq_watcher: DlqWatcherConfig,
    pub storage: StorageConfig,
    pub chain_anchor: ChainAnchorConfig,
    pub chain_contracts: ChainContractsConfig,
    pub security: SecurityConfig,
    pub logging: LoggingConfig,
}

impl AppConfig {
    pub fn load() -> Result<Self, ConfigError> {
        Self::load_dotenv()?;

        let mut builder = Self::base_builder()?;
        builder = Self::add_config_dir_sources(builder)?;
        builder = builder.add_source(
            Environment::with_prefix("APP")
                .separator("__")
                .try_parsing(true),
        );
        builder = Self::apply_legacy_env_overrides(builder)?;

        let settings = builder.build().map_err(ConfigError::Build)?;
        Self::from_settings(settings)
    }

    pub fn from_env() -> Result<Self, ConfigError> {
        Self::load()
    }

    pub fn bind_addr(&self) -> String {
        format!("{}:{}", self.http.host, self.http.port)
    }

    fn load_dotenv() -> Result<(), ConfigError> {
        match dotenvy::dotenv() {
            Ok(_) => Ok(()),
            Err(dotenvy::Error::Io(err)) if err.kind() == ErrorKind::NotFound => Ok(()),
            Err(err) => Err(ConfigError::Dotenv(err)),
        }
    }

    fn base_builder() -> Result<ConfigBuilder<config::builder::DefaultState>, ConfigError> {
        let builder = Config::builder()
            .set_default("app.app_name", "data-trading-platform")
            .map_err(ConfigError::Build)?
            .set_default("app.app_version", env!("CARGO_PKG_VERSION"))
            .map_err(ConfigError::Build)?
            .set_default("app.app_env", "local")
            .map_err(ConfigError::Build)?
            .set_default("app.tz", "Asia/Shanghai")
            .map_err(ConfigError::Build)?
            .set_default("http.host", "127.0.0.1")
            .map_err(ConfigError::Build)?
            .set_default("http.port", 8080)
            .map_err(ConfigError::Build)?
            .set_default("http.frontend_base_url", "http://localhost:3000")
            .map_err(ConfigError::Build)?
            .set_default("http.cors_allowed_origins", vec!["http://localhost:3000"])
            .map_err(ConfigError::Build)?
            .set_default("http.trusted_proxy_cidrs", Vec::<String>::new())
            .map_err(ConfigError::Build)?
            .set_default("http.openapi_auto_export", true)
            .map_err(ConfigError::Build)?
            .set_default("http.openapi_output_dir", "openapi")
            .map_err(ConfigError::Build)?
            .set_default(
                "database.url",
                "postgres://postgres:postgres@localhost:15432/data_trading",
            )
            .map_err(ConfigError::Build)?
            .set_default("database.max_connections", 16)
            .map_err(ConfigError::Build)?
            .set_default("database.min_connections", 2)
            .map_err(ConfigError::Build)?
            .set_default("database.connect_timeout_secs", 5)
            .map_err(ConfigError::Build)?
            .set_default("database.acquire_timeout_secs", 5)
            .map_err(ConfigError::Build)?
            .set_default("database.idle_timeout_secs", 300)
            .map_err(ConfigError::Build)?
            .set_default("database.max_lifetime_secs", 1800)
            .map_err(ConfigError::Build)?
            .set_default("database.sql_logging", true)
            .map_err(ConfigError::Build)?
            .set_default("database.auto_migrate", true)
            .map_err(ConfigError::Build)?
            .set_default("database.enable_sqlx_pool", true)
            .map_err(ConfigError::Build)?
            .set_default("database.sqlx_max_connections", 4)
            .map_err(ConfigError::Build)?
            .set_default("redis.enabled", true)
            .map_err(ConfigError::Build)?
            .set_default("redis.url", "redis://:redis@localhost:16379/0")
            .map_err(ConfigError::Build)?
            .set_default("redis.max_connections", 20)
            .map_err(ConfigError::Build)?
            .set_default("redis.connect_timeout_secs", 5)
            .map_err(ConfigError::Build)?
            .set_default("redis.command_timeout_secs", 3)
            .map_err(ConfigError::Build)?
            .set_default("redis.pool_timeout_secs", 5)
            .map_err(ConfigError::Build)?
            .set_default("redis.key_prefix", "dtp:dev")
            .map_err(ConfigError::Build)?
            .set_default("redis.cleanup_patterns", vec!["*"])
            .map_err(ConfigError::Build)?
            .set_default("auth.issuer", "data-trading-platform")
            .map_err(ConfigError::Build)?
            .set_default("auth.audience", "data-trading-platform-api")
            .map_err(ConfigError::Build)?
            .set_default("auth.access_token_ttl_seconds", 900)
            .map_err(ConfigError::Build)?
            .set_default("auth.refresh_token_ttl_seconds", 2_592_000)
            .map_err(ConfigError::Build)?
            .set_default("auth.login_challenge_ttl_seconds", 300)
            .map_err(ConfigError::Build)?
            .set_default("auth.email_code_ttl_seconds", 600)
            .map_err(ConfigError::Build)?
            .set_default("auth.email_code_length", 6)
            .map_err(ConfigError::Build)?
            .set_default("auth.email_code_max_attempts", 5)
            .map_err(ConfigError::Build)?
            .set_default("auth.password_min_length", 12)
            .map_err(ConfigError::Build)?
            .set_default("auth.password_max_length", 128)
            .map_err(ConfigError::Build)?
            .set_default("auth.password_argon2_memory_cost_kib", 19_456)
            .map_err(ConfigError::Build)?
            .set_default("auth.password_argon2_time_cost", 2)
            .map_err(ConfigError::Build)?
            .set_default("auth.password_argon2_parallelism", 1)
            .map_err(ConfigError::Build)?
            .set_default("auth.refresh_token_bytes", 32)
            .map_err(ConfigError::Build)?
            .set_default("auth.hmac_secret", "LunaTrade2026_SecureKey_A1x9")
            .map_err(ConfigError::Build)?
            .set_default("auth.jwt_secret", "LunaTrade2026_SecureKey_A1x9")
            .map_err(ConfigError::Build)?
            .set_default("auth.access_token_blacklist_enabled", true)
            .map_err(ConfigError::Build)?
            .set_default("auth.bootstrap_admin_username", "luna")
            .map_err(ConfigError::Build)?
            .set_default("auth.bootstrap_admin_email", "2756865549@qq.com")
            .map_err(ConfigError::Build)?
            .set_default("auth.bootstrap_admin_display_name", "luna Admin")
            .map_err(ConfigError::Build)?
            .set_default("auth.bootstrap_admin_password", "56865549Rx")
            .map_err(ConfigError::Build)?
            .set_default("auth.rate_limit.login_fail_max_attempts", 5)
            .map_err(ConfigError::Build)?
            .set_default("auth.rate_limit.login_fail_window_seconds", 900)
            .map_err(ConfigError::Build)?
            .set_default("auth.rate_limit.email_code_send_interval_seconds", 60)
            .map_err(ConfigError::Build)?
            .set_default("auth.rate_limit.email_code_daily_limit", 20)
            .map_err(ConfigError::Build)?
            .set_default("auth.rate_limit.captcha_max_attempts", 5)
            .map_err(ConfigError::Build)?
            .set_default("mail.channel", "mailpit")
            .map_err(ConfigError::Build)?
            .set_default("mail.template_dir", "templates/mail")
            .map_err(ConfigError::Build)?
            .set_default("mail.timeout_seconds", 10)
            .map_err(ConfigError::Build)?
            .set_default("mail.mailpit.smtp_host", "localhost")
            .map_err(ConfigError::Build)?
            .set_default("mail.mailpit.smtp_port", 1025)
            .map_err(ConfigError::Build)?
            .set_default("mail.mailpit.smtp_security", "smtp")
            .map_err(ConfigError::Build)?
            .set_default("mail.mailpit.smtp_username", "")
            .map_err(ConfigError::Build)?
            .set_default("mail.mailpit.smtp_password", "")
            .map_err(ConfigError::Build)?
            .set_default("mail.mailpit.from_email", "no-reply@datatrading.local")
            .map_err(ConfigError::Build)?
            .set_default("mail.mailpit.from_name", "Hermes Dev")
            .map_err(ConfigError::Build)?
            .set_default("mail.mailpit.http_base_url", "http://localhost:8025")
            .map_err(ConfigError::Build)?
            .set_default("mail.external_smtp.provider", "qq")
            .map_err(ConfigError::Build)?
            .set_default("mail.external_smtp.host", "smtp.qq.com")
            .map_err(ConfigError::Build)?
            .set_default("mail.external_smtp.port", 587)
            .map_err(ConfigError::Build)?
            .set_default("mail.external_smtp.security", "starttls")
            .map_err(ConfigError::Build)?
            .set_default("mail.external_smtp.username", "656290187@qq.com")
            .map_err(ConfigError::Build)?
            .set_default("mail.external_smtp.password", "hzcwiwsllwkvbcei")
            .map_err(ConfigError::Build)?
            .set_default("mail.external_smtp.from_email", "656290187@qq.com")
            .map_err(ConfigError::Build)?
            .set_default("mail.external_smtp.from_name", "数据交易平台")
            .map_err(ConfigError::Build)?
            .set_default("captcha.enabled", true)
            .map_err(ConfigError::Build)?
            .set_default("captcha.length", 5)
            .map_err(ConfigError::Build)?
            .set_default("captcha.width", 130)
            .map_err(ConfigError::Build)?
            .set_default("captcha.height", 40)
            .map_err(ConfigError::Build)?
            .set_default("captcha.ttl_seconds", 300)
            .map_err(ConfigError::Build)?
            .set_default("captcha.max_attempts", 5)
            .map_err(ConfigError::Build)?
            .set_default("captcha.complexity", 3)
            .map_err(ConfigError::Build)?
            .set_default("captcha.image_format", "base64")
            .map_err(ConfigError::Build)?
            .set_default("authz.cache_enabled", true)
            .map_err(ConfigError::Build)?
            .set_default("authz.cache_user_roles_ttl_seconds", 300)
            .map_err(ConfigError::Build)?
            .set_default("authz.cache_user_permissions_ttl_seconds", 300)
            .map_err(ConfigError::Build)?
            .set_default("authz.cache_resource_grants_ttl_seconds", 120)
            .map_err(ConfigError::Build)?
            .set_default("authz.decision_cache_enabled", false)
            .map_err(ConfigError::Build)?
            .set_default("authz.decision_cache_ttl_seconds", 30)
            .map_err(ConfigError::Build)?
            .set_default("authz.audit_deny_enabled", true)
            .map_err(ConfigError::Build)?
            .set_default("authz.audit_admin_action_enabled", true)
            .map_err(ConfigError::Build)?
            .set_default("catalog.default_page_size", 20)
            .map_err(ConfigError::Build)?
            .set_default("catalog.max_page_size", 100)
            .map_err(ConfigError::Build)?
            .set_default("catalog.enable_impressions", true)
            .map_err(ConfigError::Build)?
            .set_default("catalog.enable_click_tracking", true)
            .map_err(ConfigError::Build)?
            .set_default("catalog.metrics_realtime_update_enabled", true)
            .map_err(ConfigError::Build)?
            .set_default("catalog.indexer.enabled", true)
            .map_err(ConfigError::Build)?
            .set_default("catalog.indexer.lock_seconds", 60)
            .map_err(ConfigError::Build)?
            .set_default("catalog.indexer.worker_id_prefix", "catalog-indexer")
            .map_err(ConfigError::Build)?
            .set_default("catalog.indexer.max_attempts", 10)
            .map_err(ConfigError::Build)?
            .set_default("catalog.indexer.batch_size", 100)
            .map_err(ConfigError::Build)?
            .set_default("catalog.cache.product_detail_ttl_seconds", 600)
            .map_err(ConfigError::Build)?
            .set_default("catalog.cache.search_ttl_seconds", 120)
            .map_err(ConfigError::Build)?
            .set_default("catalog.cache.facets_ttl_seconds", 300)
            .map_err(ConfigError::Build)?
            .set_default("catalog.cache.categories_ttl_seconds", 1800)
            .map_err(ConfigError::Build)?
            .set_default("catalog.cache.tags_ttl_seconds", 1800)
            .map_err(ConfigError::Build)?
            .set_default("catalog.cache.seller_ttl_seconds", 600)
            .map_err(ConfigError::Build)?
            .set_default("catalog.cache.trending_ttl_seconds", 600)
            .map_err(ConfigError::Build)?
            .set_default("catalog.search.provider", "postgres")
            .map_err(ConfigError::Build)?
            .set_default("catalog.search.postgres_language", "chinese_zh")
            .map_err(ConfigError::Build)?
            .set_default("catalog.search.trigram_threshold", 0.2)
            .map_err(ConfigError::Build)?
            .set_default("catalog.search.meilisearch_endpoint", "")
            .map_err(ConfigError::Build)?
            .set_default("catalog.search.meilisearch_master_key", "")
            .map_err(ConfigError::Build)?
            .set_default("catalog.search.relevance_weights.text", 0.55)
            .map_err(ConfigError::Build)?
            .set_default("catalog.search.relevance_weights.trust", 0.20)
            .map_err(ConfigError::Build)?
            .set_default("catalog.search.relevance_weights.freshness", 0.15)
            .map_err(ConfigError::Build)?
            .set_default("catalog.search.relevance_weights.popularity", 0.10)
            .map_err(ConfigError::Build)?
            .set_default("catalog.search.freshness.default_half_life_hours", 168)
            .map_err(ConfigError::Build)?
            .set_default("catalog.search.freshness.min_half_life_hours", 1)
            .map_err(ConfigError::Build)?
            .set_default("catalog.search.freshness.max_half_life_hours", 8760)
            .map_err(ConfigError::Build)?
            .set_default(
                "catalog.search.freshness.half_life_by_update_frequency.realtime",
                6,
            )
            .map_err(ConfigError::Build)?
            .set_default(
                "catalog.search.freshness.half_life_by_update_frequency.hourly",
                12,
            )
            .map_err(ConfigError::Build)?
            .set_default(
                "catalog.search.freshness.half_life_by_update_frequency.daily",
                48,
            )
            .map_err(ConfigError::Build)?
            .set_default(
                "catalog.search.freshness.half_life_by_update_frequency.weekly",
                168,
            )
            .map_err(ConfigError::Build)?
            .set_default(
                "catalog.search.freshness.half_life_by_update_frequency.monthly",
                720,
            )
            .map_err(ConfigError::Build)?
            .set_default(
                "catalog.search.freshness.half_life_by_update_frequency.quarterly",
                2160,
            )
            .map_err(ConfigError::Build)?
            .set_default(
                "catalog.search.freshness.half_life_by_update_frequency.yearly",
                8760,
            )
            .map_err(ConfigError::Build)?
            .set_default(
                "catalog.search.freshness.half_life_by_update_frequency.on_demand",
                336,
            )
            .map_err(ConfigError::Build)?
            .set_default("payment.default_provider", "mock")
            .map_err(ConfigError::Build)?
            .set_default("payment.order_ttl_minutes", 30)
            .map_err(ConfigError::Build)?
            .set_default("payment.payment_ttl_minutes", 30)
            .map_err(ConfigError::Build)?
            .set_default("payment.currency", "CNY")
            .map_err(ConfigError::Build)?
            .set_default("payment.enable_outbox", true)
            .map_err(ConfigError::Build)?
            .set_default("payment.enable_audit_log", true)
            .map_err(ConfigError::Build)?
            .set_default("payment.mock.enabled", true)
            .map_err(ConfigError::Build)?
            .set_default("payment.mock.method", "mock_balance")
            .map_err(ConfigError::Build)?
            .set_default("payment.mock.auto_confirm", true)
            .map_err(ConfigError::Build)?
            .set_default("payment.mock.require_sufficient_balance", true)
            .map_err(ConfigError::Build)?
            .set_default("payment.mock.allow_negative_balance", false)
            .map_err(ConfigError::Build)?
            .set_default("payment.mock.buyer_default_balance", "100000.00")
            .map_err(ConfigError::Build)?
            .set_default("payment.mock.seller_default_balance", "0.00")
            .map_err(ConfigError::Build)?
            .set_default("payment.mock.admin_default_balance", "0.00")
            .map_err(ConfigError::Build)?
            .set_default("payment.mock.platform_fee_rate", "0.0000")
            .map_err(ConfigError::Build)?
            .set_default("payment.mock.create_wallet_on_register", true)
            .map_err(ConfigError::Build)?
            .set_default("license.enabled", true)
            .map_err(ConfigError::Build)?
            .set_default("license.issue_on_order_paid", true)
            .map_err(ConfigError::Build)?
            .set_default("license.token_enabled", true)
            .map_err(ConfigError::Build)?
            .set_default("license.expiring_notice_days", 7)
            .map_err(ConfigError::Build)?
            .set_default("license.chain.enabled", false)
            .map_err(ConfigError::Build)?
            .set_default("license.token.prefix", "lct")
            .map_err(ConfigError::Build)?
            .set_default("license.token.pepper", "${LICENSE_TOKEN_PEPPER}")
            .map_err(ConfigError::Build)?
            .set_default("license.token.hash_algorithm", "HMAC-SHA256")
            .map_err(ConfigError::Build)?
            .set_default("license.token.default_ttl_days", 30)
            .map_err(ConfigError::Build)?
            .set_default("delivery.broker_streaming_default", true)
            .map_err(ConfigError::Build)?
            .set_default("delivery.default_download_token_ttl_seconds", 600)
            .map_err(ConfigError::Build)?
            .set_default("delivery.default_presign_ttl_seconds", 120)
            .map_err(ConfigError::Build)?
            .set_default("delivery.token_replay_guard_ttl_seconds", 86400)
            .map_err(ConfigError::Build)?
            .set_default("delivery.session_lease_ttl_seconds", 900)
            .map_err(ConfigError::Build)?
            .set_default("delivery.quota_reservation_ttl_seconds", 300)
            .map_err(ConfigError::Build)?
            .set_default("gateway.enabled", true)
            .map_err(ConfigError::Build)?
            .set_default("gateway.provider_timeout_ms_default", 15000)
            .map_err(ConfigError::Build)?
            .set_default("gateway.max_response_bytes_default", 10485760)
            .map_err(ConfigError::Build)?
            .set_default("gateway.max_rows_default", 1000)
            .map_err(ConfigError::Build)?
            .set_default("gateway.request_id_header_name", "x-request-id")
            .map_err(ConfigError::Build)?
            .set_default("gateway.idempotency_header_name", "idempotency-key")
            .map_err(ConfigError::Build)?
            .set_default("gateway.quota_reconcile_interval_ms", 300000)
            .map_err(ConfigError::Build)?
            .set_default("gateway.apisix.sync_enabled", false)
            .map_err(ConfigError::Build)?
            .set_default("gateway.apisix.admin_url", "http://127.0.0.1:19180")
            .map_err(ConfigError::Build)?
            .set_default("gateway.apisix.admin_key", "hermes-apisix-admin-key")
            .map_err(ConfigError::Build)?
            .set_default("gateway.apisix.upstream_url", "http://127.0.0.1:8080")
            .map_err(ConfigError::Build)?
            .set_default("gateway.apisix.timeout_ms", 5000)
            .map_err(ConfigError::Build)?
            .set_default("metering.enabled", true)
            .map_err(ConfigError::Build)?
            .set_default("metering.provider", "noop")
            .map_err(ConfigError::Build)?
            .set_default("metering.export_batch_size", 100)
            .map_err(ConfigError::Build)?
            .set_default("metering.export_interval_ms", 30000)
            .map_err(ConfigError::Build)?
            .set_default("metering.openmeter.exporter_enabled", false)
            .map_err(ConfigError::Build)?
            .set_default("metering.openmeter.endpoint", "http://127.0.0.1:8888")
            .map_err(ConfigError::Build)?
            .set_default("metering.openmeter.api_token", "")
            .map_err(ConfigError::Build)?
            .set_default("metering.openmeter.source", "hermes")
            .map_err(ConfigError::Build)?
            .set_default("metering.openmeter.timeout_ms", 5000)
            .map_err(ConfigError::Build)?
            .set_default("pii.enabled", true)
            .map_err(ConfigError::Build)?
            .set_default("pii.provider", "presidio")
            .map_err(ConfigError::Build)?
            .set_default("pii.mode", "mark_only")
            .map_err(ConfigError::Build)?
            .set_default("pii.analyzer_url", "http://localhost:18300")
            .map_err(ConfigError::Build)?
            .set_default("pii.anonymizer_url", "http://localhost:18301")
            .map_err(ConfigError::Build)?
            .set_default("pii.language", "en")
            .map_err(ConfigError::Build)?
            .set_default("pii.min_confidence", 0.5)
            .map_err(ConfigError::Build)?
            .set_default(
                "pii.supported_entities",
                vec![
                    "EMAIL_ADDRESS",
                    "PHONE_NUMBER",
                    "IP_ADDRESS",
                    "PERSON",
                    "LOCATION",
                    "CREDIT_CARD",
                ],
            )
            .map_err(ConfigError::Build)?
            .set_default(
                "pii.high_risk_entities",
                vec!["cn_id_card", "bank_card", "passport"],
            )
            .map_err(ConfigError::Build)?
            .set_default("lakehouse.enabled", true)
            .map_err(ConfigError::Build)?
            .set_default(
                "lakehouse.lakekeeper_catalog_url",
                "http://localhost:18181/catalog",
            )
            .map_err(ConfigError::Build)?
            .set_default(
                "lakehouse.lakekeeper_management_url",
                "http://localhost:18181/management",
            )
            .map_err(ConfigError::Build)?
            .set_default("lakehouse.warehouse_name", "hermes")
            .map_err(ConfigError::Build)?
            .set_default("lakehouse.catalog_name", "lakekeeper")
            .map_err(ConfigError::Build)?
            .set_default("lakehouse.clickhouse_url", "http://localhost:18123")
            .map_err(ConfigError::Build)?
            .set_default("lakehouse.clickhouse_user", "default")
            .map_err(ConfigError::Build)?
            .set_default("lakehouse.clickhouse_password", "")
            .map_err(ConfigError::Build)?
            .set_default("lakehouse.clickhouse_database", "hermes_lakehouse")
            .map_err(ConfigError::Build)?
            .set_default("lakehouse.clickhouse_http_host_port", 18123)
            .map_err(ConfigError::Build)?
            .set_default("lakehouse.clickhouse_native_host_port", 19100)
            .map_err(ConfigError::Build)?
            .set_default("lakehouse.raw_bucket", "hermes-raw")
            .map_err(ConfigError::Build)?
            .set_default("lakehouse.lakehouse_bucket", "hermes-lakehouse")
            .map_err(ConfigError::Build)?
            .set_default("lakehouse.staging_bucket", "hermes-staging")
            .map_err(ConfigError::Build)?
            .set_default("lakehouse.export_bucket", "hermes-export")
            .map_err(ConfigError::Build)?
            .set_default("nats.url", "nats://localhost:14222")
            .map_err(ConfigError::Build)?
            .set_default("nats.host_port", 14222)
            .map_err(ConfigError::Build)?
            .set_default("nats.monitor_host_port", 18222)
            .map_err(ConfigError::Build)?
            .set_default("nats.environment", "dev")
            .map_err(ConfigError::Build)?
            .set_default("nats.stream_events", "HERMES_EVENTS")
            .map_err(ConfigError::Build)?
            .set_default("nats.stream_dlq", "HERMES_DLQ")
            .map_err(ConfigError::Build)?
            .set_default("outbox_relay.enabled", true)
            .map_err(ConfigError::Build)?
            .set_default("outbox_relay.batch_size", 50)
            .map_err(ConfigError::Build)?
            .set_default("outbox_relay.poll_interval_ms", 1000)
            .map_err(ConfigError::Build)?
            .set_default("outbox_relay.worker_id", "relay-local")
            .map_err(ConfigError::Build)?
            .set_default("outbox_relay.max_attempts", 10)
            .map_err(ConfigError::Build)?
            .set_default("worker.enabled", true)
            .map_err(ConfigError::Build)?
            .set_default("worker.consumer", "email-worker")
            .map_err(ConfigError::Build)?
            .set_default("worker.concurrency", 4)
            .map_err(ConfigError::Build)?
            .set_default("worker.batch_size", 32)
            .map_err(ConfigError::Build)?
            .set_default("worker.health_enabled", true)
            .map_err(ConfigError::Build)?
            .set_default("worker.health_addr", "0.0.0.0:18081")
            .map_err(ConfigError::Build)?
            .set_default("worker.auto_start_in_serve", false)
            .map_err(ConfigError::Build)?
            .set_default("worker.maintenance.enabled", true)
            .map_err(ConfigError::Build)?
            .set_default("worker.maintenance.order_timeout.enabled", true)
            .map_err(ConfigError::Build)?
            .set_default("worker.maintenance.order_timeout.interval_ms", 1000)
            .map_err(ConfigError::Build)?
            .set_default("worker.maintenance.order_timeout.batch_size", 100)
            .map_err(ConfigError::Build)?
            .set_default(
                "worker.maintenance.order_timeout.iteration_timeout_ms",
                5000,
            )
            .map_err(ConfigError::Build)?
            .set_default("worker.maintenance.payment_reconcile.enabled", true)
            .map_err(ConfigError::Build)?
            .set_default("worker.maintenance.payment_reconcile.interval_ms", 1000)
            .map_err(ConfigError::Build)?
            .set_default("worker.maintenance.payment_reconcile.batch_size", 100)
            .map_err(ConfigError::Build)?
            .set_default(
                "worker.maintenance.payment_reconcile.iteration_timeout_ms",
                10000,
            )
            .map_err(ConfigError::Build)?
            .set_default("dlq_watcher.enabled", true)
            .map_err(ConfigError::Build)?
            .set_default("storage.minio_root_user", "minioadmin")
            .map_err(ConfigError::Build)?
            .set_default("storage.minio_root_password", "minioadmin")
            .map_err(ConfigError::Build)?
            .set_default("storage.minio_api_host_port", 19000)
            .map_err(ConfigError::Build)?
            .set_default("storage.minio_console_host_port", 19001)
            .map_err(ConfigError::Build)?
            .set_default("storage.s3.endpoint", "http://localhost:19000")
            .map_err(ConfigError::Build)?
            .set_default("storage.s3.region", "us-east-1")
            .map_err(ConfigError::Build)?
            .set_default("storage.s3.access_key", "minioadmin")
            .map_err(ConfigError::Build)?
            .set_default("storage.s3.secret_key", "minioadmin")
            .map_err(ConfigError::Build)?
            .set_default("storage.s3.force_path_style", true)
            .map_err(ConfigError::Build)?
            .set_default("storage.s3.bucket_data_assets", "data-assets")
            .map_err(ConfigError::Build)?
            .set_default("storage.s3.bucket_samples", "data-samples")
            .map_err(ConfigError::Build)?
            .set_default("storage.s3.bucket_quality_reports", "quality-reports")
            .map_err(ConfigError::Build)?
            .set_default("storage.s3.bucket_exports", "exports")
            .map_err(ConfigError::Build)?
            .set_default("storage.s3.network.proxy_mode", "auto")
            .map_err(ConfigError::Build)?
            .set_default("storage.s3.network.proxy_url", Option::<String>::None)
            .map_err(ConfigError::Build)?
            .set_default(
                "storage.s3.network.no_proxy",
                vec!["127.0.0.1", "localhost"],
            )
            .map_err(ConfigError::Build)?
            .set_default("storage.s3.retry.head_max_attempts", 4)
            .map_err(ConfigError::Build)?
            .set_default("storage.s3.retry.head_base_delay_ms", 80)
            .map_err(ConfigError::Build)?
            .set_default("storage.s3.retry.head_max_delay_ms", 800)
            .map_err(ConfigError::Build)?
            .set_default("storage.s3.retry.head_jitter", true)
            .map_err(ConfigError::Build)?
            .set_default("chain_anchor.enabled", false)
            .map_err(ConfigError::Build)?
            .set_default("chain_anchor.register_in_worker_main", false)
            .map_err(ConfigError::Build)?
            .set_default("chain_anchor.default_network", "anvil_local")
            .map_err(ConfigError::Build)?
            .set_default("chain_anchor.worker_id_prefix", "chain-worker")
            .map_err(ConfigError::Build)?
            .set_default("chain_anchor.poll_interval_ms", 1000)
            .map_err(ConfigError::Build)?
            .set_default("chain_anchor.job_lock_seconds", 60)
            .map_err(ConfigError::Build)?
            .set_default("chain_anchor.receipt_poll_interval_seconds", 3)
            .map_err(ConfigError::Build)?
            .set_default("chain_anchor.receipt_timeout_seconds", 120)
            .map_err(ConfigError::Build)?
            .set_default("chain_anchor.finality_confirmations", 1)
            .map_err(ConfigError::Build)?
            .set_default("chain_anchor.retry.max_attempts", 10)
            .map_err(ConfigError::Build)?
            .set_default("chain_anchor.retry.initial_backoff_seconds", 5)
            .map_err(ConfigError::Build)?
            .set_default("chain_anchor.retry.max_backoff_seconds", 300)
            .map_err(ConfigError::Build)?
            .set_default(
                "chain_anchor.wallets.anchor.address",
                "0x0000000000000000000000000000000000000000",
            )
            .map_err(ConfigError::Build)?
            .set_default(
                "chain_anchor.wallets.anchor.private_key_env",
                "CHAIN_ANCHOR_PRIVATE_KEY",
            )
            .map_err(ConfigError::Build)?
            .set_default(
                "chain_anchor.wallets.deployer.address",
                "0x0000000000000000000000000000000000000000",
            )
            .map_err(ConfigError::Build)?
            .set_default(
                "chain_anchor.wallets.deployer.private_key_env",
                "CHAIN_DEPLOYER_PRIVATE_KEY",
            )
            .map_err(ConfigError::Build)?
            .set_default(
                "chain_anchor.wallets.automation.address",
                "0x0000000000000000000000000000000000000000",
            )
            .map_err(ConfigError::Build)?
            .set_default(
                "chain_anchor.wallets.automation.private_key_env",
                "CHAIN_AUTOMATION_PRIVATE_KEY",
            )
            .map_err(ConfigError::Build)?
            .set_default("chain_anchor.networks.anvil_local.chain_id", 31337)
            .map_err(ConfigError::Build)?
            .set_default(
                "chain_anchor.networks.anvil_local.rpc_url",
                "http://localhost:8545",
            )
            .map_err(ConfigError::Build)?
            .set_default("chain_anchor.networks.anvil_local.explorer_base_url", "")
            .map_err(ConfigError::Build)?
            .set_default(
                "chain_anchor.networks.anvil_local.finality_confirmations",
                1,
            )
            .map_err(ConfigError::Build)?
            .set_default("chain_anchor.salt_manager.enabled", true)
            .map_err(ConfigError::Build)?
            .set_default(
                "chain_anchor.salt_manager.root_key_env",
                "CHAIN_SALT_ROOT_KEY",
            )
            .map_err(ConfigError::Build)?
            .set_default(
                "chain_anchor.salt_manager.asset_salt_env",
                "CHAIN_SALT_ASSET",
            )
            .map_err(ConfigError::Build)?
            .set_default(
                "chain_anchor.salt_manager.version_salt_env",
                "CHAIN_SALT_VERSION",
            )
            .map_err(ConfigError::Build)?
            .set_default(
                "chain_anchor.salt_manager.quality_salt_env",
                "CHAIN_SALT_QUALITY",
            )
            .map_err(ConfigError::Build)?
            .set_default(
                "chain_anchor.salt_manager.license_salt_env",
                "CHAIN_SALT_LICENSE",
            )
            .map_err(ConfigError::Build)?
            .set_default(
                "chain_anchor.salt_manager.grant_salt_env",
                "CHAIN_SALT_GRANT",
            )
            .map_err(ConfigError::Build)?
            .set_default(
                "chain_anchor.salt_manager.delivery_salt_env",
                "CHAIN_SALT_DELIVERY",
            )
            .map_err(ConfigError::Build)?
            .set_default(
                "chain_anchor.salt_manager.usage_salt_env",
                "CHAIN_SALT_USAGE",
            )
            .map_err(ConfigError::Build)?
            .set_default(
                "chain_anchor.salt_manager.audit_salt_env",
                "CHAIN_SALT_AUDIT",
            )
            .map_err(ConfigError::Build)?
            .set_default(
                "chain_anchor.canonical_policy.volatile_fields",
                vec![
                    "created_at",
                    "updated_at",
                    "occurred_at",
                    "submitted_at",
                    "confirmed_at",
                    "anchored_at",
                    "trace_id",
                    "request_id",
                    "correlation_id",
                    "event_id",
                    "idempotency_key",
                    "updated_by",
                ],
            )
            .map_err(ConfigError::Build)?
            .set_default(
                "chain_anchor.canonical_policy.sensitive_fields",
                vec![
                    "buyer_id",
                    "seller_id",
                    "api_key",
                    "token",
                    "credential",
                    "secret",
                    "private_key",
                    "password",
                ],
            )
            .map_err(ConfigError::Build)?
            .set_default(
                "chain_contracts.registry",
                "0x0000000000000000000000000000000000000000",
            )
            .map_err(ConfigError::Build)?
            .set_default(
                "chain_contracts.data_asset_certificate",
                "0x0000000000000000000000000000000000000000",
            )
            .map_err(ConfigError::Build)?
            .set_default(
                "chain_contracts.data_version_registry",
                "0x0000000000000000000000000000000000000000",
            )
            .map_err(ConfigError::Build)?
            .set_default(
                "chain_contracts.quality_profile_registry",
                "0x0000000000000000000000000000000000000000",
            )
            .map_err(ConfigError::Build)?
            .set_default(
                "chain_contracts.license_proof_registry",
                "0x0000000000000000000000000000000000000000",
            )
            .map_err(ConfigError::Build)?
            .set_default(
                "chain_contracts.access_grant_proof_registry",
                "0x0000000000000000000000000000000000000000",
            )
            .map_err(ConfigError::Build)?
            .set_default(
                "chain_contracts.delivery_proof_registry",
                "0x0000000000000000000000000000000000000000",
            )
            .map_err(ConfigError::Build)?
            .set_default(
                "chain_contracts.usage_merkle_anchor",
                "0x0000000000000000000000000000000000000000",
            )
            .map_err(ConfigError::Build)?
            .set_default(
                "chain_contracts.contract_automation_executor",
                "0x0000000000000000000000000000000000000000",
            )
            .map_err(ConfigError::Build)?
            .set_default(
                "chain_contracts.dispute_evidence_registry",
                "0x0000000000000000000000000000000000000000",
            )
            .map_err(ConfigError::Build)?
            .set_default("security.jwt_access_token_ttl_seconds", 900)
            .map_err(ConfigError::Build)?
            .set_default("security.jwt_refresh_token_ttl_seconds", 2592000)
            .map_err(ConfigError::Build)?
            .set_default("security.jwt_secret", "LunaTrade2026_SecureKey_A1x9") // 以 70-auth.toml 中的 jwt_secret 为准
            .map_err(ConfigError::Build)?
            .set_default("security.password_pepper", "LunaTrade2026_SecureKey_A1x9")
            .map_err(ConfigError::Build)?
            .set_default("logging.app_name", "data-trading-platform")
            .map_err(ConfigError::Build)?
            .set_default("logging.app_version", env!("CARGO_PKG_VERSION"))
            .map_err(ConfigError::Build)?
            .set_default("logging.environment", "local")
            .map_err(ConfigError::Build)?
            .set_default(
                "logging.rust_log",
                "info,tower_http=info,hyper=warn,h2=warn",
            )
            .map_err(ConfigError::Build)?
            .set_default("logging.log_level", "info")
            .map_err(ConfigError::Build)?
            .set_default("logging.log_format", "pretty")
            .map_err(ConfigError::Build)?
            .set_default("logging.log_output", "stdout")
            .map_err(ConfigError::Build)?
            .set_default("logging.file.dir", "logs")
            .map_err(ConfigError::Build)?
            .set_default("logging.file.prefix", "api")
            .map_err(ConfigError::Build)?
            .set_default("logging.file.rotation", "daily")
            .map_err(ConfigError::Build)?
            .set_default("logging.file.non_blocking", true)
            .map_err(ConfigError::Build)?;

        Ok(builder)
    }

    fn add_config_dir_sources(
        mut builder: ConfigBuilder<config::builder::DefaultState>,
    ) -> Result<ConfigBuilder<config::builder::DefaultState>, ConfigError> {
        let config_dir = env::var("APP_CONFIG_DIR")
            .or_else(|_| {
                // Tests run from crate directories (e.g. backend/crates/api-server/),
                // so the config/ dir is two levels up. Try CARGO_MANIFEST_DIR first.
                // 从 crate 的编译时清单目录出发，向上两级进入 `config` 目录。如果该目录存在则返回其路径字符串，否则返回 `VarError::NotPresent`
                let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
                let workspace_config = manifest.join("..").join("..").join("config");
                if workspace_config.is_dir() {
                    Ok(workspace_config.to_string_lossy().to_string())
                } else {
                    Err(env::VarError::NotPresent)
                }
            })
            .unwrap_or_else(|_| "config".to_string());
        let path = Path::new(&config_dir);
        if !path.exists() {
            return Ok(builder);
        }
        if !path.is_dir() {
            return Err(ConfigError::Validation {
                field: "APP_CONFIG_DIR",
                reason: format!("{config_dir} is not a directory"),
            });
        }

        let mut files: Vec<PathBuf> = fs::read_dir(path)?
            .filter_map(|entry| entry.ok().map(|item| item.path()))
            .filter(|p| p.extension().map(|ext| ext == "toml").unwrap_or(false))
            .collect();

        files.sort();

        for file in files {
            builder = builder.add_source(File::from(file).required(false));
        }

        Ok(builder)
    }

    fn apply_legacy_env_overrides(
        mut builder: ConfigBuilder<config::builder::DefaultState>,
    ) -> Result<ConfigBuilder<config::builder::DefaultState>, ConfigError> {
        // 尝试从环境变量 `env_key` 读取值，如果设置则用 `set_override` 覆盖配置构建器中的 `config_key`
        fn override_if_set(
            mut builder: ConfigBuilder<config::builder::DefaultState>,
            env_key: &str,
            config_key: &str,
        ) -> Result<ConfigBuilder<config::builder::DefaultState>, ConfigError> {
            if let Ok(v) = env::var(env_key) {
                builder = builder
                    .set_override(config_key, v)
                    .map_err(ConfigError::Build)?;
            }
            Ok(builder)
        }

        builder = override_if_set(builder, "TZ", "app.tz")?;
        builder = override_if_set(builder, "APP_NAME", "app.app_name")?;
        builder = override_if_set(builder, "APP_VERSION", "app.app_version")?;
        builder = override_if_set(builder, "APP_ENV", "app.app_env")?;
        builder = override_if_set(builder, "APP_HOST", "http.host")?;
        builder = override_if_set(builder, "APP_PORT", "http.port")?;
        builder = override_if_set(builder, "FRONTEND_BASE_URL", "http.frontend_base_url")?;
        if let Ok(v) = env::var("CORS_ALLOWED_ORIGINS") {
            let origins: Vec<String> = v
                .split(',')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned)
                .collect();
            if !origins.is_empty() {
                builder = builder
                    .set_override("http.cors_allowed_origins", origins)
                    .map_err(ConfigError::Build)?;
            }
        }
        builder = override_if_set(builder, "OPENAPI_AUTO_EXPORT", "http.openapi_auto_export")?;
        builder = override_if_set(builder, "OPENAPI_OUTPUT_DIR", "http.openapi_output_dir")?;
        builder = override_if_set(builder, "PII_ENABLED", "pii.enabled")?;
        builder = override_if_set(builder, "PII_PROVIDER", "pii.provider")?;
        builder = override_if_set(builder, "PII_MODE", "pii.mode")?;
        builder = override_if_set(builder, "PII_ANALYZER_URL", "pii.analyzer_url")?;
        builder = override_if_set(builder, "PII_ANONYMIZER_URL", "pii.anonymizer_url")?;
        builder = override_if_set(builder, "PII_LANGUAGE", "pii.language")?;
        builder = override_if_set(builder, "PII_MIN_CONFIDENCE", "pii.min_confidence")?;

        builder = override_if_set(builder, "DATABASE_URL", "database.url")?;
        builder = override_if_set(
            builder,
            "DATABASE_MAX_CONNECTIONS",
            "database.max_connections",
        )?;
        builder = override_if_set(
            builder,
            "DATABASE_MIN_CONNECTIONS",
            "database.min_connections",
        )?;
        builder = override_if_set(
            builder,
            "DATABASE_CONNECT_TIMEOUT_SECS",
            "database.connect_timeout_secs",
        )?;
        builder = override_if_set(
            builder,
            "DATABASE_ACQUIRE_TIMEOUT_SECS",
            "database.acquire_timeout_secs",
        )?;
        builder = override_if_set(
            builder,
            "DATABASE_IDLE_TIMEOUT_SECS",
            "database.idle_timeout_secs",
        )?;
        builder = override_if_set(
            builder,
            "DATABASE_MAX_LIFETIME_SECS",
            "database.max_lifetime_secs",
        )?;
        builder = override_if_set(builder, "DATABASE_SQL_LOGGING", "database.sql_logging")?;
        builder = override_if_set(builder, "DATABASE_AUTO_MIGRATE", "database.auto_migrate")?;
        builder = override_if_set(
            builder,
            "DATABASE_ENABLE_SQLX_POOL",
            "database.enable_sqlx_pool",
        )?;
        builder = override_if_set(
            builder,
            "DATABASE_SQLX_MAX_CONNECTIONS",
            "database.sqlx_max_connections",
        )?;

        builder = override_if_set(builder, "REDIS_ENABLED", "redis.enabled")?;
        builder = override_if_set(builder, "REDIS_URL", "redis.url")?;
        builder = override_if_set(builder, "REDIS_MAX_CONNECTIONS", "redis.max_connections")?;
        builder = override_if_set(
            builder,
            "REDIS_CONNECT_TIMEOUT_SECS",
            "redis.connect_timeout_secs",
        )?;
        builder = override_if_set(
            builder,
            "REDIS_COMMAND_TIMEOUT_SECS",
            "redis.command_timeout_secs",
        )?;
        builder = override_if_set(
            builder,
            "REDIS_POOL_TIMEOUT_SECS",
            "redis.pool_timeout_secs",
        )?;
        builder = override_if_set(builder, "REDIS_KEY_PREFIX", "redis.key_prefix")?;
        if let Ok(v) = env::var("REDIS_CLEANUP_PATTERNS") {
            let patterns: Vec<String> = v
                .split(',')
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned)
                .collect();
            if !patterns.is_empty() {
                builder = builder
                    .set_override("redis.cleanup_patterns", patterns)
                    .map_err(ConfigError::Build)?;
            }
        }

        builder = override_if_set(builder, "APP__AUTH__ISSUER", "auth.issuer")?;
        builder = override_if_set(builder, "APP__AUTH__AUDIENCE", "auth.audience")?;
        builder = override_if_set(
            builder,
            "APP__AUTH__ACCESS_TOKEN_TTL_SECONDS",
            "auth.access_token_ttl_seconds",
        )?;
        builder = override_if_set(
            builder,
            "APP__AUTH__REFRESH_TOKEN_TTL_SECONDS",
            "auth.refresh_token_ttl_seconds",
        )?;
        builder = override_if_set(
            builder,
            "APP__AUTH__LOGIN_CHALLENGE_TTL_SECONDS",
            "auth.login_challenge_ttl_seconds",
        )?;
        builder = override_if_set(
            builder,
            "APP__AUTH__EMAIL_CODE_TTL_SECONDS",
            "auth.email_code_ttl_seconds",
        )?;
        builder = override_if_set(
            builder,
            "APP__AUTH__EMAIL_CODE_LENGTH",
            "auth.email_code_length",
        )?;
        builder = override_if_set(
            builder,
            "APP__AUTH__EMAIL_CODE_MAX_ATTEMPTS",
            "auth.email_code_max_attempts",
        )?;
        builder = override_if_set(
            builder,
            "APP__AUTH__PASSWORD_MIN_LENGTH",
            "auth.password_min_length",
        )?;
        builder = override_if_set(
            builder,
            "APP__AUTH__PASSWORD_MAX_LENGTH",
            "auth.password_max_length",
        )?;
        builder = override_if_set(
            builder,
            "APP__AUTH__PASSWORD_ARGON2_MEMORY_COST_KIB",
            "auth.password_argon2_memory_cost_kib",
        )?;
        builder = override_if_set(
            builder,
            "APP__AUTH__PASSWORD_ARGON2_TIME_COST",
            "auth.password_argon2_time_cost",
        )?;
        builder = override_if_set(
            builder,
            "APP__AUTH__PASSWORD_ARGON2_PARALLELISM",
            "auth.password_argon2_parallelism",
        )?;
        builder = override_if_set(
            builder,
            "APP__AUTH__REFRESH_TOKEN_BYTES",
            "auth.refresh_token_bytes",
        )?;
        builder = override_if_set(builder, "APP__AUTH__HMAC_SECRET", "auth.hmac_secret")?;
        builder = override_if_set(builder, "APP__AUTH__JWT_SECRET", "auth.jwt_secret")?;
        builder = override_if_set(
            builder,
            "APP__AUTH__ACCESS_TOKEN_BLACKLIST_ENABLED",
            "auth.access_token_blacklist_enabled",
        )?;
        builder = override_if_set(
            builder,
            "APP__AUTH__BOOTSTRAP_ADMIN_USERNAME",
            "auth.bootstrap_admin_username",
        )?;
        builder = override_if_set(
            builder,
            "APP__AUTH__BOOTSTRAP_ADMIN_EMAIL",
            "auth.bootstrap_admin_email",
        )?;
        builder = override_if_set(
            builder,
            "APP__AUTH__BOOTSTRAP_ADMIN_DISPLAY_NAME",
            "auth.bootstrap_admin_display_name",
        )?;
        builder = override_if_set(
            builder,
            "APP__AUTH__BOOTSTRAP_ADMIN_PASSWORD",
            "auth.bootstrap_admin_password",
        )?;

        builder = override_if_set(builder, "APP__MAIL__CHANNEL", "mail.channel")?;
        builder = override_if_set(builder, "APP__MAIL__TEMPLATE_DIR", "mail.template_dir")?;
        builder = override_if_set(
            builder,
            "APP__MAIL__TIMEOUT_SECONDS",
            "mail.timeout_seconds",
        )?;
        builder = override_if_set(
            builder,
            "APP__MAIL__MAILPIT__SMTP_HOST",
            "mail.mailpit.smtp_host",
        )?;
        builder = override_if_set(
            builder,
            "APP__MAIL__MAILPIT__SMTP_PORT",
            "mail.mailpit.smtp_port",
        )?;
        builder = override_if_set(
            builder,
            "APP__MAIL__MAILPIT__SMTP_SECURITY",
            "mail.mailpit.smtp_security",
        )?;
        builder = override_if_set(
            builder,
            "APP__MAIL__MAILPIT__SMTP_USERNAME",
            "mail.mailpit.smtp_username",
        )?;
        builder = override_if_set(
            builder,
            "APP__MAIL__MAILPIT__SMTP_PASSWORD",
            "mail.mailpit.smtp_password",
        )?;
        builder = override_if_set(
            builder,
            "APP__MAIL__MAILPIT__FROM_EMAIL",
            "mail.mailpit.from_email",
        )?;
        builder = override_if_set(
            builder,
            "APP__MAIL__MAILPIT__FROM_NAME",
            "mail.mailpit.from_name",
        )?;
        builder = override_if_set(
            builder,
            "APP__MAIL__MAILPIT__HTTP_BASE_URL",
            "mail.mailpit.http_base_url",
        )?;
        builder = override_if_set(
            builder,
            "APP__MAIL__EXTERNAL_SMTP__PROVIDER",
            "mail.external_smtp.provider",
        )?;
        builder = override_if_set(
            builder,
            "APP__MAIL__EXTERNAL_SMTP__HOST",
            "mail.external_smtp.host",
        )?;
        builder = override_if_set(
            builder,
            "APP__MAIL__EXTERNAL_SMTP__PORT",
            "mail.external_smtp.port",
        )?;
        builder = override_if_set(
            builder,
            "APP__MAIL__EXTERNAL_SMTP__SECURITY",
            "mail.external_smtp.security",
        )?;
        builder = override_if_set(
            builder,
            "APP__MAIL__EXTERNAL_SMTP__USERNAME",
            "mail.external_smtp.username",
        )?;
        builder = override_if_set(
            builder,
            "APP__MAIL__EXTERNAL_SMTP__PASSWORD",
            "mail.external_smtp.password",
        )?;
        builder = override_if_set(
            builder,
            "APP__MAIL__EXTERNAL_SMTP__FROM_EMAIL",
            "mail.external_smtp.from_email",
        )?;
        builder = override_if_set(
            builder,
            "APP__MAIL__EXTERNAL_SMTP__FROM_NAME",
            "mail.external_smtp.from_name",
        )?;

        builder = override_if_set(builder, "APP__CAPTCHA__ENABLED", "captcha.enabled")?;
        builder = override_if_set(builder, "APP__CAPTCHA__LENGTH", "captcha.length")?;
        builder = override_if_set(builder, "APP__CAPTCHA__WIDTH", "captcha.width")?;
        builder = override_if_set(builder, "APP__CAPTCHA__HEIGHT", "captcha.height")?;
        builder = override_if_set(builder, "APP__CAPTCHA__TTL_SECONDS", "captcha.ttl_seconds")?;
        builder = override_if_set(
            builder,
            "APP__CAPTCHA__MAX_ATTEMPTS",
            "captcha.max_attempts",
        )?;
        builder = override_if_set(builder, "APP__CAPTCHA__COMPLEXITY", "captcha.complexity")?;
        builder = override_if_set(
            builder,
            "APP__CAPTCHA__IMAGE_FORMAT",
            "captcha.image_format",
        )?;
        builder = override_if_set(builder, "AUTHZ_CACHE_ENABLED", "authz.cache_enabled")?;
        builder = override_if_set(
            builder,
            "AUTHZ_CACHE_USER_ROLES_TTL_SECONDS",
            "authz.cache_user_roles_ttl_seconds",
        )?;
        builder = override_if_set(
            builder,
            "AUTHZ_CACHE_USER_PERMISSIONS_TTL_SECONDS",
            "authz.cache_user_permissions_ttl_seconds",
        )?;
        builder = override_if_set(
            builder,
            "AUTHZ_CACHE_RESOURCE_GRANTS_TTL_SECONDS",
            "authz.cache_resource_grants_ttl_seconds",
        )?;
        builder = override_if_set(
            builder,
            "AUTHZ_DECISION_CACHE_ENABLED",
            "authz.decision_cache_enabled",
        )?;
        builder = override_if_set(
            builder,
            "AUTHZ_DECISION_CACHE_TTL_SECONDS",
            "authz.decision_cache_ttl_seconds",
        )?;
        builder = override_if_set(
            builder,
            "AUTHZ_AUDIT_DENY_ENABLED",
            "authz.audit_deny_enabled",
        )?;
        builder = override_if_set(
            builder,
            "AUTHZ_AUDIT_ADMIN_ACTION_ENABLED",
            "authz.audit_admin_action_enabled",
        )?;
        builder = override_if_set(
            builder,
            "PAYMENT_DEFAULT_PROVIDER",
            "payment.default_provider",
        )?;
        builder = override_if_set(
            builder,
            "PAYMENT_ORDER_TTL_MINUTES",
            "payment.order_ttl_minutes",
        )?;
        builder = override_if_set(
            builder,
            "PAYMENT_PAYMENT_TTL_MINUTES",
            "payment.payment_ttl_minutes",
        )?;
        builder = override_if_set(builder, "PAYMENT_CURRENCY", "payment.currency")?;
        builder = override_if_set(builder, "PAYMENT_ENABLE_OUTBOX", "payment.enable_outbox")?;
        builder = override_if_set(
            builder,
            "PAYMENT_ENABLE_AUDIT_LOG",
            "payment.enable_audit_log",
        )?;
        builder = override_if_set(builder, "MOCK_PAYMENT_ENABLED", "payment.mock.enabled")?;
        builder = override_if_set(builder, "MOCK_PAYMENT_METHOD", "payment.mock.method")?;
        builder = override_if_set(
            builder,
            "MOCK_PAYMENT_AUTO_CONFIRM",
            "payment.mock.auto_confirm",
        )?;
        builder = override_if_set(
            builder,
            "MOCK_PAYMENT_REQUIRE_SUFFICIENT_BALANCE",
            "payment.mock.require_sufficient_balance",
        )?;
        builder = override_if_set(
            builder,
            "MOCK_PAYMENT_ALLOW_NEGATIVE_BALANCE",
            "payment.mock.allow_negative_balance",
        )?;
        builder = override_if_set(
            builder,
            "MOCK_BUYER_DEFAULT_BALANCE",
            "payment.mock.buyer_default_balance",
        )?;
        builder = override_if_set(
            builder,
            "MOCK_SELLER_DEFAULT_BALANCE",
            "payment.mock.seller_default_balance",
        )?;
        builder = override_if_set(
            builder,
            "MOCK_ADMIN_DEFAULT_BALANCE",
            "payment.mock.admin_default_balance",
        )?;
        builder = override_if_set(
            builder,
            "MOCK_PLATFORM_FEE_RATE",
            "payment.mock.platform_fee_rate",
        )?;
        builder = override_if_set(
            builder,
            "MOCK_CREATE_WALLET_ON_REGISTER",
            "payment.mock.create_wallet_on_register",
        )?;
        builder = override_if_set(builder, "LICENSE_ENABLED", "license.enabled")?;
        builder = override_if_set(
            builder,
            "LICENSE_ISSUE_ON_ORDER_PAID",
            "license.issue_on_order_paid",
        )?;
        builder = override_if_set(builder, "LICENSE_TOKEN_ENABLED", "license.token_enabled")?;
        builder = override_if_set(
            builder,
            "LICENSE_EXPIRING_NOTICE_DAYS",
            "license.expiring_notice_days",
        )?;
        builder = override_if_set(builder, "LICENSE_CHAIN_ENABLED", "license.chain.enabled")?;
        builder = override_if_set(builder, "LICENSE_TOKEN_PREFIX", "license.token.prefix")?;
        builder = override_if_set(builder, "LICENSE_TOKEN_PEPPER", "license.token.pepper")?;
        builder = override_if_set(
            builder,
            "LICENSE_TOKEN_HASH_ALGORITHM",
            "license.token.hash_algorithm",
        )?;
        builder = override_if_set(
            builder,
            "LICENSE_TOKEN_DEFAULT_TTL_DAYS",
            "license.token.default_ttl_days",
        )?;
        builder = override_if_set(builder, "LAKEHOUSE_ENABLED", "lakehouse.enabled")?;
        builder = override_if_set(
            builder,
            "LAKEKEEPER_CATALOG_URL",
            "lakehouse.lakekeeper_catalog_url",
        )?;
        builder = override_if_set(
            builder,
            "LAKEKEEPER_MANAGEMENT_URL",
            "lakehouse.lakekeeper_management_url",
        )?;
        builder = override_if_set(
            builder,
            "LAKEHOUSE_WAREHOUSE_NAME",
            "lakehouse.warehouse_name",
        )?;
        builder = override_if_set(builder, "LAKEHOUSE_CATALOG_NAME", "lakehouse.catalog_name")?;
        builder = override_if_set(builder, "CLICKHOUSE_URL", "lakehouse.clickhouse_url")?;
        builder = override_if_set(builder, "CLICKHOUSE_USER", "lakehouse.clickhouse_user")?;
        builder = override_if_set(
            builder,
            "CLICKHOUSE_PASSWORD",
            "lakehouse.clickhouse_password",
        )?;
        builder = override_if_set(
            builder,
            "CLICKHOUSE_DATABASE",
            "lakehouse.clickhouse_database",
        )?;
        builder = override_if_set(
            builder,
            "CLICKHOUSE_HTTP_HOST_PORT",
            "lakehouse.clickhouse_http_host_port",
        )?;
        builder = override_if_set(
            builder,
            "CLICKHOUSE_NATIVE_HOST_PORT",
            "lakehouse.clickhouse_native_host_port",
        )?;
        builder = override_if_set(builder, "LAKEHOUSE_RAW_BUCKET", "lakehouse.raw_bucket")?;
        builder = override_if_set(
            builder,
            "LAKEHOUSE_LAKEHOUSE_BUCKET",
            "lakehouse.lakehouse_bucket",
        )?;
        builder = override_if_set(
            builder,
            "LAKEHOUSE_STAGING_BUCKET",
            "lakehouse.staging_bucket",
        )?;
        builder = override_if_set(
            builder,
            "LAKEHOUSE_EXPORT_BUCKET",
            "lakehouse.export_bucket",
        )?;

        builder = override_if_set(builder, "NATS_HOST_PORT", "nats.host_port")?;
        builder = override_if_set(builder, "NATS_MONITOR_HOST_PORT", "nats.monitor_host_port")?;
        builder = override_if_set(builder, "NATS_URL", "nats.url")?;
        builder = override_if_set(builder, "NATS_ENVIRONMENT", "nats.environment")?;
        builder = override_if_set(builder, "NATS_STREAM_EVENTS", "nats.stream_events")?;
        builder = override_if_set(builder, "NATS_STREAM_DLQ", "nats.stream_dlq")?;

        builder = override_if_set(builder, "OUTBOX_RELAY_ENABLED", "outbox_relay.enabled")?;
        builder = override_if_set(
            builder,
            "OUTBOX_RELAY_BATCH_SIZE",
            "outbox_relay.batch_size",
        )?;
        builder = override_if_set(
            builder,
            "OUTBOX_RELAY_POLL_INTERVAL_MS",
            "outbox_relay.poll_interval_ms",
        )?;
        builder = override_if_set(builder, "OUTBOX_RELAY_WORKER_ID", "outbox_relay.worker_id")?;
        builder = override_if_set(
            builder,
            "OUTBOX_RELAY_MAX_ATTEMPTS",
            "outbox_relay.max_attempts",
        )?;

        builder = override_if_set(builder, "WORKER_ENABLED", "worker.enabled")?;
        builder = override_if_set(builder, "WORKER_CONSUMER", "worker.consumer")?;
        builder = override_if_set(builder, "WORKER_CONCURRENCY", "worker.concurrency")?;
        builder = override_if_set(builder, "WORKER_BATCH_SIZE", "worker.batch_size")?;
        builder = override_if_set(builder, "WORKER_HEALTH_ENABLED", "worker.health_enabled")?;
        builder = override_if_set(builder, "WORKER_HEALTH_ADDR", "worker.health_addr")?;
        builder = override_if_set(
            builder,
            "WORKER_AUTO_START_IN_SERVE",
            "worker.auto_start_in_serve",
        )?;
        builder = override_if_set(
            builder,
            "WORKER_MAINTENANCE_ENABLED",
            "worker.maintenance.enabled",
        )?;
        builder = override_if_set(
            builder,
            "WORKER_ORDER_TIMEOUT_ENABLED",
            "worker.maintenance.order_timeout.enabled",
        )?;
        builder = override_if_set(
            builder,
            "WORKER_ORDER_TIMEOUT_INTERVAL_MS",
            "worker.maintenance.order_timeout.interval_ms",
        )?;
        builder = override_if_set(
            builder,
            "WORKER_ORDER_TIMEOUT_BATCH_SIZE",
            "worker.maintenance.order_timeout.batch_size",
        )?;
        builder = override_if_set(
            builder,
            "WORKER_ORDER_TIMEOUT_ITERATION_TIMEOUT_MS",
            "worker.maintenance.order_timeout.iteration_timeout_ms",
        )?;
        builder = override_if_set(
            builder,
            "WORKER_PAYMENT_RECONCILE_ENABLED",
            "worker.maintenance.payment_reconcile.enabled",
        )?;
        builder = override_if_set(
            builder,
            "WORKER_PAYMENT_RECONCILE_INTERVAL_MS",
            "worker.maintenance.payment_reconcile.interval_ms",
        )?;
        builder = override_if_set(
            builder,
            "WORKER_PAYMENT_RECONCILE_BATCH_SIZE",
            "worker.maintenance.payment_reconcile.batch_size",
        )?;
        builder = override_if_set(
            builder,
            "WORKER_PAYMENT_RECONCILE_ITERATION_TIMEOUT_MS",
            "worker.maintenance.payment_reconcile.iteration_timeout_ms",
        )?;

        builder = override_if_set(builder, "DLQ_WATCHER_ENABLED", "dlq_watcher.enabled")?;

        builder = override_if_set(builder, "MINIO_ROOT_USER", "storage.minio_root_user")?;
        builder = override_if_set(
            builder,
            "MINIO_ROOT_PASSWORD",
            "storage.minio_root_password",
        )?;
        builder = override_if_set(
            builder,
            "MINIO_API_HOST_PORT",
            "storage.minio_api_host_port",
        )?;
        builder = override_if_set(
            builder,
            "MINIO_CONSOLE_HOST_PORT",
            "storage.minio_console_host_port",
        )?;
        builder = override_if_set(builder, "S3_ENDPOINT", "storage.s3.endpoint")?;
        builder = override_if_set(builder, "S3_REGION", "storage.s3.region")?;
        builder = override_if_set(builder, "S3_ACCESS_KEY", "storage.s3.access_key")?;
        builder = override_if_set(builder, "S3_SECRET_KEY", "storage.s3.secret_key")?;
        builder = override_if_set(
            builder,
            "S3_FORCE_PATH_STYLE",
            "storage.s3.force_path_style",
        )?;
        builder = override_if_set(
            builder,
            "S3_BUCKET_DATA_ASSETS",
            "storage.s3.bucket_data_assets",
        )?;
        builder = override_if_set(builder, "S3_BUCKET_SAMPLES", "storage.s3.bucket_samples")?;
        builder = override_if_set(
            builder,
            "S3_BUCKET_QUALITY_REPORTS",
            "storage.s3.bucket_quality_reports",
        )?;
        builder = override_if_set(builder, "S3_BUCKET_EXPORTS", "storage.s3.bucket_exports")?;
        builder = override_if_set(builder, "S3_PROXY_MODE", "storage.s3.network.proxy_mode")?;
        builder = override_if_set(builder, "S3_PROXY_URL", "storage.s3.network.proxy_url")?;
        builder = override_if_set(builder, "S3_NO_PROXY", "storage.s3.network.no_proxy")?;
        builder = override_if_set(
            builder,
            "S3_HEAD_MAX_ATTEMPTS",
            "storage.s3.retry.head_max_attempts",
        )?;
        builder = override_if_set(
            builder,
            "S3_HEAD_BASE_DELAY_MS",
            "storage.s3.retry.head_base_delay_ms",
        )?;
        builder = override_if_set(
            builder,
            "S3_HEAD_MAX_DELAY_MS",
            "storage.s3.retry.head_max_delay_ms",
        )?;
        builder = override_if_set(builder, "S3_HEAD_JITTER", "storage.s3.retry.head_jitter")?;

        builder = override_if_set(builder, "CHAIN_ANCHOR_ENABLED", "chain_anchor.enabled")?;
        builder = override_if_set(
            builder,
            "CHAIN_REGISTER_IN_WORKER_MAIN",
            "chain_anchor.register_in_worker_main",
        )?;
        builder = override_if_set(
            builder,
            "CHAIN_ANCHOR_DEFAULT_NETWORK",
            "chain_anchor.default_network",
        )?;
        builder = override_if_set(
            builder,
            "CHAIN_ANCHOR_WORKER_ID_PREFIX",
            "chain_anchor.worker_id_prefix",
        )?;
        builder = override_if_set(
            builder,
            "CHAIN_ANCHOR_POLL_INTERVAL_MS",
            "chain_anchor.poll_interval_ms",
        )?;
        builder = override_if_set(
            builder,
            "CHAIN_ANCHOR_JOB_LOCK_SECONDS",
            "chain_anchor.job_lock_seconds",
        )?;
        builder = override_if_set(
            builder,
            "CHAIN_RECEIPT_POLL_INTERVAL_SECONDS",
            "chain_anchor.receipt_poll_interval_seconds",
        )?;
        builder = override_if_set(
            builder,
            "CHAIN_RECEIPT_TIMEOUT_SECONDS",
            "chain_anchor.receipt_timeout_seconds",
        )?;
        builder = override_if_set(
            builder,
            "CHAIN_FINALITY_CONFIRMATIONS",
            "chain_anchor.finality_confirmations",
        )?;
        builder = override_if_set(
            builder,
            "CHAIN_RETRY_MAX_ATTEMPTS",
            "chain_anchor.retry.max_attempts",
        )?;
        builder = override_if_set(
            builder,
            "CHAIN_RETRY_INITIAL_BACKOFF_SECONDS",
            "chain_anchor.retry.initial_backoff_seconds",
        )?;
        builder = override_if_set(
            builder,
            "CHAIN_RETRY_MAX_BACKOFF_SECONDS",
            "chain_anchor.retry.max_backoff_seconds",
        )?;
        builder = override_if_set(
            builder,
            "CHAIN_ANCHOR_WALLET_ADDRESS",
            "chain_anchor.wallets.anchor.address",
        )?;
        builder = override_if_set(
            builder,
            "CHAIN_ANCHOR_PRIVATE_KEY_ENV",
            "chain_anchor.wallets.anchor.private_key_env",
        )?;
        builder = override_if_set(
            builder,
            "CHAIN_DEPLOYER_WALLET_ADDRESS",
            "chain_anchor.wallets.deployer.address",
        )?;
        builder = override_if_set(
            builder,
            "CHAIN_DEPLOYER_PRIVATE_KEY_ENV",
            "chain_anchor.wallets.deployer.private_key_env",
        )?;
        builder = override_if_set(
            builder,
            "CHAIN_AUTOMATION_WALLET_ADDRESS",
            "chain_anchor.wallets.automation.address",
        )?;
        builder = override_if_set(
            builder,
            "CHAIN_AUTOMATION_PRIVATE_KEY_ENV",
            "chain_anchor.wallets.automation.private_key_env",
        )?;
        builder = override_if_set(
            builder,
            "CHAIN_SALT_MANAGER_ENABLED",
            "chain_anchor.salt_manager.enabled",
        )?;
        builder = override_if_set(
            builder,
            "CHAIN_SALT_ROOT_KEY_ENV",
            "chain_anchor.salt_manager.root_key_env",
        )?;

        builder = override_if_set(
            builder,
            "CHAIN_CONTRACT_REGISTRY",
            "chain_contracts.registry",
        )?;
        builder = override_if_set(
            builder,
            "CHAIN_CONTRACT_DATA_ASSET_CERTIFICATE",
            "chain_contracts.data_asset_certificate",
        )?;
        builder = override_if_set(
            builder,
            "CHAIN_CONTRACT_DATA_VERSION_REGISTRY",
            "chain_contracts.data_version_registry",
        )?;
        builder = override_if_set(
            builder,
            "CHAIN_CONTRACT_QUALITY_PROFILE_REGISTRY",
            "chain_contracts.quality_profile_registry",
        )?;
        builder = override_if_set(
            builder,
            "CHAIN_CONTRACT_LICENSE_PROOF_REGISTRY",
            "chain_contracts.license_proof_registry",
        )?;
        builder = override_if_set(
            builder,
            "CHAIN_CONTRACT_ACCESS_GRANT_PROOF_REGISTRY",
            "chain_contracts.access_grant_proof_registry",
        )?;
        builder = override_if_set(
            builder,
            "CHAIN_CONTRACT_DELIVERY_PROOF_REGISTRY",
            "chain_contracts.delivery_proof_registry",
        )?;
        builder = override_if_set(
            builder,
            "CHAIN_CONTRACT_USAGE_MERKLE_ANCHOR",
            "chain_contracts.usage_merkle_anchor",
        )?;
        builder = override_if_set(
            builder,
            "CHAIN_CONTRACT_AUTOMATION_EXECUTOR",
            "chain_contracts.contract_automation_executor",
        )?;
        builder = override_if_set(
            builder,
            "CHAIN_CONTRACT_DISPUTE_EVIDENCE_REGISTRY",
            "chain_contracts.dispute_evidence_registry",
        )?;

        builder = override_if_set(
            builder,
            "JWT_ACCESS_TOKEN_TTL_SECONDS",
            "security.jwt_access_token_ttl_seconds",
        )?;
        builder = override_if_set(
            builder,
            "JWT_REFRESH_TOKEN_TTL_SECONDS",
            "security.jwt_refresh_token_ttl_seconds",
        )?;
        builder = override_if_set(builder, "APP_NAME", "logging.app_name")?;
        builder = override_if_set(builder, "APP_VERSION", "logging.app_version")?;
        builder = override_if_set(builder, "APP_ENV", "logging.environment")?;
        builder = override_if_set(builder, "LOG_FORMAT", "logging.log_format")?;
        builder = override_if_set(builder, "LOG_OUTPUT", "logging.log_output")?;
        builder = override_if_set(builder, "LOG_FILE_DIR", "logging.file.dir")?;
        builder = override_if_set(builder, "LOG_FILE_PREFIX", "logging.file.prefix")?;
        builder = override_if_set(builder, "LOG_FILE_ROTATION", "logging.file.rotation")?;
        builder = override_if_set(
            builder,
            "LOG_FILE_NON_BLOCKING",
            "logging.file.non_blocking",
        )?;

        let mut rust_log_overridden = false;

        if let Ok(v) = env::var("RUST_LOG") {
            rust_log_overridden = true;
            builder = builder
                .set_override("logging.rust_log", v.clone())
                .map_err(ConfigError::Build)?;
            if let Some(level) = v
                .split(',')
                .next()
                .map(str::trim)
                .filter(|item| !item.is_empty())
            {
                builder = builder
                    .set_override("logging.log_level", level)
                    .map_err(ConfigError::Build)?;
            }
        }

        if let Ok(v) = env::var("LOG_LEVEL") {
            builder = builder
                .set_override("logging.log_level", v.clone())
                .map_err(ConfigError::Build)?;
            if !rust_log_overridden {
                builder = builder
                    .set_override("logging.rust_log", v)
                    .map_err(ConfigError::Build)?;
            }
        }

        Ok(builder)
    }

    fn from_settings(settings: Config) -> Result<Self, ConfigError> {
        let mut parsed: Self = settings
            .try_deserialize()
            .map_err(ConfigError::Deserialize)?;

        parsed.expand_env_templates()?;

        // Keep logging metadata aligned with app metadata unless explicitly overridden.
        parsed.logging.app_name = parsed.app.app_name.clone();
        parsed.logging.app_version = parsed.app.app_version.clone();
        parsed.logging.environment = parsed.app.app_env.clone();
        parsed.logging.timezone = parsed.app.tz.clone();

        parsed.validate()?;
        Ok(parsed)
    }

    fn expand_env_templates(&mut self) -> Result<(), ConfigError> {
        // 遍历配置中的所有字段，将包含环境变量模板的字符串替换为实际环境变量的值
        //
        // 实现 shell 风格的 `${VAR}` 替换。
        // 解析输入字符串，遇到 `${...}` 就替换为同名环境变量的值；如果没有闭合的 `}` 则原样保留；环境变量不存在则返回错误。
        // 例如 `"${HOME}/data"` 会变成 `"/home/user/data"`。
        fn expand(value: &str) -> Result<String, ConfigError> {
            let mut output = String::new();
            let mut rest = value;
            while let Some(start) = rest.find("${") {
                output.push_str(&rest[..start]);
                let after = &rest[start + 2..];
                if let Some(end) = after.find('}') {
                    let key = &after[..end];
                    let v = env::var(key).map_err(|_| ConfigError::Validation {
                        field: "env_template",
                        reason: format!(
                            "environment variable '{key}' referenced in config but not set"
                        ),
                    })?;
                    output.push_str(&v);
                    rest = &after[end + 1..];
                } else {
                    output.push_str(&rest[start..]);
                    rest = "";
                }
            }
            output.push_str(rest);
            Ok(output)
        }

        self.auth.hmac_secret = SecretString::from(expand(self.auth.hmac_secret.expose_secret())?);
        self.auth.jwt_secret = SecretString::from(expand(self.auth.jwt_secret.expose_secret())?);
        self.auth.bootstrap_admin_username = expand(&self.auth.bootstrap_admin_username)?;
        self.auth.bootstrap_admin_email = expand(&self.auth.bootstrap_admin_email)?;
        self.auth.bootstrap_admin_display_name = expand(&self.auth.bootstrap_admin_display_name)?;
        self.auth.bootstrap_admin_password =
            SecretString::from(expand(self.auth.bootstrap_admin_password.expose_secret())?);
        self.mail.template_dir = expand(&self.mail.template_dir)?;
        self.mail.mailpit.smtp_host = expand(&self.mail.mailpit.smtp_host)?;
        self.mail.mailpit.smtp_username = expand(&self.mail.mailpit.smtp_username)?;
        self.mail.mailpit.smtp_password =
            SecretString::from(expand(self.mail.mailpit.smtp_password.expose_secret())?);
        self.mail.mailpit.from_email = expand(&self.mail.mailpit.from_email)?;
        self.mail.mailpit.from_name = expand(&self.mail.mailpit.from_name)?;
        self.mail.mailpit.http_base_url = expand(&self.mail.mailpit.http_base_url)?;
        self.mail.external_smtp.provider = expand(&self.mail.external_smtp.provider)?;
        self.mail.external_smtp.host = expand(&self.mail.external_smtp.host)?;
        self.mail.external_smtp.username = expand(&self.mail.external_smtp.username)?;
        self.mail.external_smtp.password =
            SecretString::from(expand(self.mail.external_smtp.password.expose_secret())?);
        self.mail.external_smtp.from_email = expand(&self.mail.external_smtp.from_email)?;
        self.mail.external_smtp.from_name = expand(&self.mail.external_smtp.from_name)?;
        self.license.token.prefix = expand(&self.license.token.prefix)?;
        self.license.token.pepper =
            SecretString::from(expand(self.license.token.pepper.expose_secret())?);
        self.license.token.hash_algorithm = expand(&self.license.token.hash_algorithm)?;

        Ok(())
    }

    fn validate(&self) -> Result<(), ConfigError> {
        require_non_empty("app.app_name", &self.app.app_name)?;
        require_non_empty("app.app_version", &self.app.app_version)?;
        require_non_empty("app.tz", &self.app.tz)?;

        require_port("http.port", self.http.port)?;
        require_non_empty("http.frontend_base_url", &self.http.frontend_base_url)?;
        if self.http.cors_allowed_origins.is_empty() {
            return Err(ConfigError::Validation {
                field: "http.cors_allowed_origins",
                reason: "must not be empty".to_string(),
            });
        }
        for (idx, origin) in self.http.cors_allowed_origins.iter().enumerate() {
            if origin.trim().is_empty() {
                return Err(ConfigError::Validation {
                    field: "http.cors_allowed_origins",
                    reason: format!("origin at index {idx} is empty"),
                });
            }
        }
        for (idx, cidr) in self.http.trusted_proxy_cidrs.iter().enumerate() {
            if cidr.trim().is_empty() {
                return Err(ConfigError::Validation {
                    field: "http.trusted_proxy_cidrs",
                    reason: format!("cidr at index {idx} is empty"),
                });
            }
            if cidr.parse::<IpNet>().is_err() {
                return Err(ConfigError::Validation {
                    field: "http.trusted_proxy_cidrs",
                    reason: format!("cidr at index {idx} is invalid: {cidr}"),
                });
            }
        }
        require_non_empty("http.openapi_output_dir", &self.http.openapi_output_dir)?;
        require_non_empty("pii.provider", &self.pii.provider)?;
        require_non_empty("pii.analyzer_url", &self.pii.analyzer_url)?;
        require_non_empty("pii.anonymizer_url", &self.pii.anonymizer_url)?;
        require_non_empty("pii.language", &self.pii.language)?;
        if !(0.0..=1.0).contains(&self.pii.min_confidence) {
            return Err(ConfigError::Validation {
                field: "pii.min_confidence",
                reason: "must be between 0 and 1".to_string(),
            });
        }
        if self.pii.supported_entities.is_empty() {
            return Err(ConfigError::Validation {
                field: "pii.supported_entities",
                reason: "must not be empty".to_string(),
            });
        }
        if self.pii.high_risk_entities.is_empty() {
            return Err(ConfigError::Validation {
                field: "pii.high_risk_entities",
                reason: "must not be empty".to_string(),
            });
        }

        require_non_empty("database.url", self.database.url.expose_secret())?;
        require_positive_u64(
            "database.max_connections",
            u64::from(self.database.max_connections),
        )?;
        require_positive_u64(
            "database.min_connections",
            u64::from(self.database.min_connections),
        )?;
        require_positive_u64(
            "database.connect_timeout_secs",
            self.database.connect_timeout_secs,
        )?;
        require_positive_u64(
            "database.acquire_timeout_secs",
            self.database.acquire_timeout_secs,
        )?;
        require_positive_u64(
            "database.idle_timeout_secs",
            self.database.idle_timeout_secs,
        )?;
        require_positive_u64(
            "database.max_lifetime_secs",
            self.database.max_lifetime_secs,
        )?;
        require_positive_u64(
            "database.sqlx_max_connections",
            u64::from(self.database.sqlx_max_connections),
        )?;

        require_non_empty("redis.url", self.redis.url.expose_secret())?;
        require_positive_u64("redis.max_connections", self.redis.max_connections as u64)?;
        require_positive_u64(
            "redis.connect_timeout_secs",
            self.redis.connect_timeout_secs,
        )?;
        require_positive_u64(
            "redis.command_timeout_secs",
            self.redis.command_timeout_secs,
        )?;
        require_positive_u64("redis.pool_timeout_secs", self.redis.pool_timeout_secs)?;
        if self.redis.cleanup_patterns.is_empty() {
            return Err(ConfigError::Validation {
                field: "redis.cleanup_patterns",
                reason: "must not be empty".to_string(),
            });
        }
        for (idx, pattern) in self.redis.cleanup_patterns.iter().enumerate() {
            if pattern.trim().is_empty() {
                return Err(ConfigError::Validation {
                    field: "redis.cleanup_patterns",
                    reason: format!("item at index {idx} must not be blank"),
                });
            }
        }

        require_non_empty("auth.issuer", &self.auth.issuer)?;
        require_non_empty("auth.audience", &self.auth.audience)?;
        require_positive_u64(
            "auth.access_token_ttl_seconds",
            self.auth.access_token_ttl_seconds,
        )?;
        require_positive_u64(
            "auth.refresh_token_ttl_seconds",
            self.auth.refresh_token_ttl_seconds,
        )?;
        require_positive_u64(
            "auth.login_challenge_ttl_seconds",
            self.auth.login_challenge_ttl_seconds,
        )?;
        require_positive_u64(
            "auth.email_code_ttl_seconds",
            self.auth.email_code_ttl_seconds,
        )?;
        require_positive_u64(
            "auth.email_code_max_attempts",
            self.auth.email_code_max_attempts,
        )?;
        require_positive_u64("auth.password_min_length", self.auth.password_min_length)?;
        require_positive_u64("auth.password_max_length", self.auth.password_max_length)?;
        require_non_empty("auth.hmac_secret", self.auth.hmac_secret.expose_secret())?;
        require_non_empty("auth.jwt_secret", self.auth.jwt_secret.expose_secret())?;
        require_non_empty(
            "auth.bootstrap_admin_username",
            &self.auth.bootstrap_admin_username,
        )?;
        require_non_empty(
            "auth.bootstrap_admin_email",
            &self.auth.bootstrap_admin_email,
        )?;
        require_non_empty(
            "auth.bootstrap_admin_display_name",
            &self.auth.bootstrap_admin_display_name,
        )?;
        require_non_empty(
            "auth.bootstrap_admin_password",
            self.auth.bootstrap_admin_password.expose_secret(),
        )?;
        if self.app.app_env != AppEnv::Local && !self.auth.access_token_blacklist_enabled {
            return Err(ConfigError::Validation {
                field: "auth.access_token_blacklist_enabled",
                reason: "must be true outside local environment to enforce token revocation"
                    .to_string(),
            });
        }

        require_non_empty("mail.template_dir", &self.mail.template_dir)?;
        require_positive_u64("mail.timeout_seconds", self.mail.timeout_seconds)?;
        require_non_empty("mail.mailpit.smtp_host", &self.mail.mailpit.smtp_host)?;
        require_port("mail.mailpit.smtp_port", self.mail.mailpit.smtp_port)?;
        require_non_empty("mail.mailpit.from_email", &self.mail.mailpit.from_email)?;
        require_non_empty("mail.mailpit.from_name", &self.mail.mailpit.from_name)?;
        require_non_empty(
            "mail.mailpit.http_base_url",
            &self.mail.mailpit.http_base_url,
        )?;
        require_non_empty(
            "mail.external_smtp.provider",
            &self.mail.external_smtp.provider,
        )?;
        require_non_empty("mail.external_smtp.host", &self.mail.external_smtp.host)?;
        require_port("mail.external_smtp.port", self.mail.external_smtp.port)?;
        require_non_empty(
            "mail.external_smtp.from_email",
            &self.mail.external_smtp.from_email,
        )?;
        require_non_empty(
            "mail.external_smtp.from_name",
            &self.mail.external_smtp.from_name,
        )?;

        require_positive_u64("captcha.length", self.captcha.length as u64)?;
        require_positive_u64("captcha.width", self.captcha.width as u64)?;
        require_positive_u64("captcha.height", self.captcha.height as u64)?;
        require_positive_u64("captcha.ttl_seconds", self.captcha.ttl_seconds)?;
        require_positive_u64("captcha.max_attempts", self.captcha.max_attempts)?;
        require_positive_u64("captcha.complexity", self.captcha.complexity as u64)?;

        require_positive_u64(
            "authz.cache_user_roles_ttl_seconds",
            self.authz.cache_user_roles_ttl_seconds,
        )?;
        require_positive_u64(
            "authz.cache_user_permissions_ttl_seconds",
            self.authz.cache_user_permissions_ttl_seconds,
        )?;
        require_positive_u64(
            "authz.cache_resource_grants_ttl_seconds",
            self.authz.cache_resource_grants_ttl_seconds,
        )?;
        require_positive_u64(
            "authz.decision_cache_ttl_seconds",
            self.authz.decision_cache_ttl_seconds,
        )?;
        require_positive_u64("catalog.default_page_size", self.catalog.default_page_size)?;
        require_positive_u64("catalog.max_page_size", self.catalog.max_page_size)?;
        require_positive_u64(
            "catalog.indexer.lock_seconds",
            self.catalog.indexer.lock_seconds,
        )?;
        require_positive_u64(
            "catalog.indexer.max_attempts",
            self.catalog.indexer.max_attempts,
        )?;
        require_positive_u64(
            "catalog.indexer.batch_size",
            self.catalog.indexer.batch_size,
        )?;
        require_positive_u64(
            "catalog.cache.product_detail_ttl_seconds",
            self.catalog.cache.product_detail_ttl_seconds,
        )?;
        require_positive_u64(
            "catalog.cache.search_ttl_seconds",
            self.catalog.cache.search_ttl_seconds,
        )?;
        require_positive_u64(
            "catalog.cache.facets_ttl_seconds",
            self.catalog.cache.facets_ttl_seconds,
        )?;
        require_positive_u64(
            "catalog.cache.categories_ttl_seconds",
            self.catalog.cache.categories_ttl_seconds,
        )?;
        require_positive_u64(
            "catalog.cache.tags_ttl_seconds",
            self.catalog.cache.tags_ttl_seconds,
        )?;
        require_positive_u64(
            "catalog.cache.seller_ttl_seconds",
            self.catalog.cache.seller_ttl_seconds,
        )?;
        require_positive_u64(
            "catalog.cache.trending_ttl_seconds",
            self.catalog.cache.trending_ttl_seconds,
        )?;
        require_non_empty(
            "catalog.indexer.worker_id_prefix",
            &self.catalog.indexer.worker_id_prefix,
        )?;
        require_non_empty("catalog.search.provider", &self.catalog.search.provider)?;
        require_non_empty(
            "catalog.search.postgres_language",
            &self.catalog.search.postgres_language,
        )?;
        if !(0.0..=1.0).contains(&self.catalog.search.trigram_threshold) {
            return Err(ConfigError::Validation {
                field: "catalog.search.trigram_threshold",
                reason: "must be between 0 and 1".to_string(),
            });
        }
        if self
            .catalog
            .search
            .provider
            .eq_ignore_ascii_case("meilisearch")
            && self.catalog.search.meilisearch_endpoint.trim().is_empty()
        {
            return Err(ConfigError::Validation {
                field: "catalog.search.meilisearch_endpoint",
                reason: "is required when provider=meilisearch".to_string(),
            });
        }
        let weights = &self.catalog.search.relevance_weights;
        if weights.text < 0.0
            || weights.trust < 0.0
            || weights.freshness < 0.0
            || weights.popularity < 0.0
        {
            return Err(ConfigError::Validation {
                field: "catalog.search.relevance_weights",
                reason: "all weights must be non-negative".to_string(),
            });
        }
        if (weights.text + weights.trust + weights.freshness + weights.popularity) <= f64::EPSILON {
            return Err(ConfigError::Validation {
                field: "catalog.search.relevance_weights",
                reason: "at least one weight must be greater than zero".to_string(),
            });
        }
        let freshness = &self.catalog.search.freshness;
        require_positive_u64(
            "catalog.search.freshness.default_half_life_hours",
            freshness.default_half_life_hours,
        )?;
        require_positive_u64(
            "catalog.search.freshness.min_half_life_hours",
            freshness.min_half_life_hours,
        )?;
        require_positive_u64(
            "catalog.search.freshness.max_half_life_hours",
            freshness.max_half_life_hours,
        )?;
        if freshness.min_half_life_hours > freshness.max_half_life_hours {
            return Err(ConfigError::Validation {
                field: "catalog.search.freshness",
                reason: "min_half_life_hours must be <= max_half_life_hours".to_string(),
            });
        }
        if freshness.default_half_life_hours < freshness.min_half_life_hours
            || freshness.default_half_life_hours > freshness.max_half_life_hours
        {
            return Err(ConfigError::Validation {
                field: "catalog.search.freshness.default_half_life_hours",
                reason: "must be within [min_half_life_hours, max_half_life_hours]".to_string(),
            });
        }
        for (key, value) in &freshness.half_life_by_update_frequency {
            if key.trim().is_empty() {
                return Err(ConfigError::Validation {
                    field: "catalog.search.freshness.half_life_by_update_frequency",
                    reason: "frequency key cannot be empty".to_string(),
                });
            }
            if *value < freshness.min_half_life_hours || *value > freshness.max_half_life_hours {
                return Err(ConfigError::Validation {
                    field: "catalog.search.freshness.half_life_by_update_frequency",
                    reason: "half-life must be within [min_half_life_hours, max_half_life_hours]"
                        .to_string(),
                });
            }
        }
        require_non_empty("payment.default_provider", &self.payment.default_provider)?;
        require_positive_u64("payment.order_ttl_minutes", self.payment.order_ttl_minutes)?;
        require_positive_u64(
            "payment.payment_ttl_minutes",
            self.payment.payment_ttl_minutes,
        )?;
        require_non_empty("payment.currency", &self.payment.currency)?;
        if self.payment.currency.len() != 3
            || self.payment.currency != self.payment.currency.to_ascii_uppercase()
        {
            return Err(ConfigError::Validation {
                field: "payment.currency",
                reason: "must be uppercase 3-char code".to_string(),
            });
        }
        require_non_empty("payment.mock.method", &self.payment.mock.method)?;
        require_non_empty(
            "payment.mock.buyer_default_balance",
            &self.payment.mock.buyer_default_balance,
        )?;
        require_non_empty(
            "payment.mock.seller_default_balance",
            &self.payment.mock.seller_default_balance,
        )?;
        require_non_empty(
            "payment.mock.admin_default_balance",
            &self.payment.mock.admin_default_balance,
        )?;
        require_non_empty(
            "payment.mock.platform_fee_rate",
            &self.payment.mock.platform_fee_rate,
        )?;
        require_non_empty("license.token.prefix", &self.license.token.prefix)?;
        require_non_empty(
            "license.token.pepper",
            self.license.token.pepper.expose_secret(),
        )?;
        require_non_empty(
            "license.token.hash_algorithm",
            &self.license.token.hash_algorithm,
        )?;
        if self.license.token.default_ttl_days < 0 {
            return Err(ConfigError::Validation {
                field: "license.token.default_ttl_days",
                reason: "must be >= 0".to_string(),
            });
        }
        if self.license.expiring_notice_days < 0 {
            return Err(ConfigError::Validation {
                field: "license.expiring_notice_days",
                reason: "must be >= 0".to_string(),
            });
        }
        if self.delivery.default_download_token_ttl_seconds <= 0 {
            return Err(ConfigError::Validation {
                field: "delivery.default_download_token_ttl_seconds",
                reason: "must be > 0".to_string(),
            });
        }
        if self.delivery.default_presign_ttl_seconds <= 0 {
            return Err(ConfigError::Validation {
                field: "delivery.default_presign_ttl_seconds",
                reason: "must be > 0".to_string(),
            });
        }
        if self.delivery.token_replay_guard_ttl_seconds <= 0 {
            return Err(ConfigError::Validation {
                field: "delivery.token_replay_guard_ttl_seconds",
                reason: "must be > 0".to_string(),
            });
        }
        if self.delivery.session_lease_ttl_seconds <= 0 {
            return Err(ConfigError::Validation {
                field: "delivery.session_lease_ttl_seconds",
                reason: "must be > 0".to_string(),
            });
        }
        if self.delivery.quota_reservation_ttl_seconds <= 0 {
            return Err(ConfigError::Validation {
                field: "delivery.quota_reservation_ttl_seconds",
                reason: "must be > 0".to_string(),
            });
        }
        if self.gateway.provider_timeout_ms_default <= 0 {
            return Err(ConfigError::Validation {
                field: "gateway.provider_timeout_ms_default",
                reason: "must be > 0".to_string(),
            });
        }
        if self.gateway.max_response_bytes_default <= 0 {
            return Err(ConfigError::Validation {
                field: "gateway.max_response_bytes_default",
                reason: "must be > 0".to_string(),
            });
        }
        if self.gateway.max_rows_default <= 0 {
            return Err(ConfigError::Validation {
                field: "gateway.max_rows_default",
                reason: "must be > 0".to_string(),
            });
        }
        require_non_empty(
            "gateway.request_id_header_name",
            &self.gateway.request_id_header_name,
        )?;
        require_non_empty(
            "gateway.idempotency_header_name",
            &self.gateway.idempotency_header_name,
        )?;
        require_positive_u64(
            "gateway.quota_reconcile_interval_ms",
            self.gateway.quota_reconcile_interval_ms,
        )?;
        require_non_empty("gateway.apisix.admin_url", &self.gateway.apisix.admin_url)?;
        require_non_empty(
            "gateway.apisix.upstream_url",
            &self.gateway.apisix.upstream_url,
        )?;
        require_positive_u64("gateway.apisix.timeout_ms", self.gateway.apisix.timeout_ms)?;
        require_non_empty("metering.provider", &self.metering.provider)?;
        require_positive_u64(
            "metering.export_batch_size",
            self.metering.export_batch_size,
        )?;
        require_positive_u64(
            "metering.export_interval_ms",
            self.metering.export_interval_ms,
        )?;
        require_non_empty(
            "metering.openmeter.endpoint",
            &self.metering.openmeter.endpoint,
        )?;
        require_non_empty("metering.openmeter.source", &self.metering.openmeter.source)?;
        require_positive_u64(
            "metering.openmeter.timeout_ms",
            self.metering.openmeter.timeout_ms,
        )?;

        require_non_empty(
            "lakehouse.lakekeeper_catalog_url",
            &self.lakehouse.lakekeeper_catalog_url,
        )?;
        require_non_empty(
            "lakehouse.lakekeeper_management_url",
            &self.lakehouse.lakekeeper_management_url,
        )?;
        require_non_empty("lakehouse.warehouse_name", &self.lakehouse.warehouse_name)?;
        require_non_empty("lakehouse.catalog_name", &self.lakehouse.catalog_name)?;
        require_non_empty("lakehouse.clickhouse_url", &self.lakehouse.clickhouse_url)?;
        require_non_empty("lakehouse.clickhouse_user", &self.lakehouse.clickhouse_user)?;
        require_non_empty(
            "lakehouse.clickhouse_database",
            &self.lakehouse.clickhouse_database,
        )?;
        require_port(
            "lakehouse.clickhouse_http_host_port",
            self.lakehouse.clickhouse_http_host_port,
        )?;
        require_port(
            "lakehouse.clickhouse_native_host_port",
            self.lakehouse.clickhouse_native_host_port,
        )?;
        require_non_empty("lakehouse.raw_bucket", &self.lakehouse.raw_bucket)?;
        require_non_empty(
            "lakehouse.lakehouse_bucket",
            &self.lakehouse.lakehouse_bucket,
        )?;
        require_non_empty("lakehouse.staging_bucket", &self.lakehouse.staging_bucket)?;
        require_non_empty("lakehouse.export_bucket", &self.lakehouse.export_bucket)?;

        require_non_empty("nats.url", &self.nats.url)?;
        require_port("nats.host_port", self.nats.host_port)?;
        require_port("nats.monitor_host_port", self.nats.monitor_host_port)?;
        require_non_empty("nats.environment", &self.nats.environment)?;
        require_non_empty("nats.stream_events", &self.nats.stream_events)?;
        require_non_empty("nats.stream_dlq", &self.nats.stream_dlq)?;

        require_positive_u64("outbox_relay.batch_size", self.outbox_relay.batch_size)?;
        require_positive_u64(
            "outbox_relay.poll_interval_ms",
            self.outbox_relay.poll_interval_ms,
        )?;
        require_positive_u64("outbox_relay.max_attempts", self.outbox_relay.max_attempts)?;
        require_non_empty("outbox_relay.worker_id", &self.outbox_relay.worker_id)?;

        require_non_empty("worker.consumer", &self.worker.consumer)?;
        require_positive_u64("worker.concurrency", self.worker.concurrency)?;
        require_positive_u64("worker.batch_size", self.worker.batch_size)?;
        require_non_empty("worker.health_addr", &self.worker.health_addr)?;
        require_positive_u64(
            "worker.maintenance.order_timeout.interval_ms",
            self.worker.maintenance.order_timeout.interval_ms,
        )?;
        require_positive_u64(
            "worker.maintenance.order_timeout.batch_size",
            self.worker.maintenance.order_timeout.batch_size,
        )?;
        require_positive_u64(
            "worker.maintenance.order_timeout.iteration_timeout_ms",
            self.worker.maintenance.order_timeout.iteration_timeout_ms,
        )?;
        require_positive_u64(
            "worker.maintenance.payment_reconcile.interval_ms",
            self.worker.maintenance.payment_reconcile.interval_ms,
        )?;
        require_positive_u64(
            "worker.maintenance.payment_reconcile.batch_size",
            self.worker.maintenance.payment_reconcile.batch_size,
        )?;
        require_positive_u64(
            "worker.maintenance.payment_reconcile.iteration_timeout_ms",
            self.worker
                .maintenance
                .payment_reconcile
                .iteration_timeout_ms,
        )?;

        require_non_empty("storage.minio_root_user", &self.storage.minio_root_user)?;
        require_non_empty(
            "storage.minio_root_password",
            self.storage.minio_root_password.expose_secret(),
        )?;
        require_port(
            "storage.minio_api_host_port",
            self.storage.minio_api_host_port,
        )?;
        require_port(
            "storage.minio_console_host_port",
            self.storage.minio_console_host_port,
        )?;
        require_non_empty("storage.s3.endpoint", &self.storage.s3.endpoint)?;
        require_non_empty("storage.s3.region", &self.storage.s3.region)?;
        require_non_empty("storage.s3.access_key", &self.storage.s3.access_key)?;
        require_non_empty(
            "storage.s3.secret_key",
            self.storage.s3.secret_key.expose_secret(),
        )?;
        require_non_empty(
            "storage.s3.bucket_data_assets",
            &self.storage.s3.bucket_data_assets,
        )?;
        require_non_empty("storage.s3.bucket_samples", &self.storage.s3.bucket_samples)?;
        require_non_empty(
            "storage.s3.bucket_quality_reports",
            &self.storage.s3.bucket_quality_reports,
        )?;
        require_non_empty("storage.s3.bucket_exports", &self.storage.s3.bucket_exports)?;
        if matches!(self.storage.s3.network.proxy_mode, S3ProxyMode::Custom) {
            let proxy_url = self
                .storage
                .s3
                .network
                .proxy_url
                .as_deref()
                .unwrap_or_default()
                .trim()
                .to_string();
            if proxy_url.is_empty() {
                return Err(ConfigError::Validation {
                    field: "storage.s3.network.proxy_url",
                    reason: "is required when proxy_mode=custom".to_string(),
                });
            }
        }
        if self.storage.s3.retry.head_max_attempts == 0 {
            return Err(ConfigError::Validation {
                field: "storage.s3.retry.head_max_attempts",
                reason: "must be > 0".to_string(),
            });
        }
        if self.storage.s3.retry.head_base_delay_ms == 0 {
            return Err(ConfigError::Validation {
                field: "storage.s3.retry.head_base_delay_ms",
                reason: "must be > 0".to_string(),
            });
        }
        if self.storage.s3.retry.head_max_delay_ms == 0 {
            return Err(ConfigError::Validation {
                field: "storage.s3.retry.head_max_delay_ms",
                reason: "must be > 0".to_string(),
            });
        }
        if self.storage.s3.retry.head_base_delay_ms > self.storage.s3.retry.head_max_delay_ms {
            return Err(ConfigError::Validation {
                field: "storage.s3.retry.head_base_delay_ms",
                reason: "must be <= head_max_delay_ms".to_string(),
            });
        }

        require_non_empty(
            "chain_anchor.default_network",
            &self.chain_anchor.default_network,
        )?;
        require_non_empty(
            "chain_anchor.worker_id_prefix",
            &self.chain_anchor.worker_id_prefix,
        )?;
        if self
            .chain_anchor
            .canonical_policy
            .volatile_fields
            .is_empty()
        {
            return Err(ConfigError::Validation {
                field: "chain_anchor.canonical_policy.volatile_fields",
                reason: "must contain at least one field".to_string(),
            });
        }
        if self
            .chain_anchor
            .canonical_policy
            .sensitive_fields
            .is_empty()
        {
            return Err(ConfigError::Validation {
                field: "chain_anchor.canonical_policy.sensitive_fields",
                reason: "must contain at least one field".to_string(),
            });
        }
        require_positive_u64(
            "chain_anchor.poll_interval_ms",
            self.chain_anchor.poll_interval_ms,
        )?;
        require_positive_u64(
            "chain_anchor.job_lock_seconds",
            self.chain_anchor.job_lock_seconds,
        )?;
        require_positive_u64(
            "chain_anchor.receipt_poll_interval_seconds",
            self.chain_anchor.receipt_poll_interval_seconds,
        )?;
        require_positive_u64(
            "chain_anchor.receipt_timeout_seconds",
            self.chain_anchor.receipt_timeout_seconds,
        )?;
        require_positive_u64(
            "chain_anchor.finality_confirmations",
            self.chain_anchor.finality_confirmations,
        )?;
        require_positive_u64(
            "chain_anchor.retry.max_attempts",
            self.chain_anchor.retry.max_attempts,
        )?;
        require_positive_u64(
            "chain_anchor.retry.initial_backoff_seconds",
            self.chain_anchor.retry.initial_backoff_seconds,
        )?;
        require_positive_u64(
            "chain_anchor.retry.max_backoff_seconds",
            self.chain_anchor.retry.max_backoff_seconds,
        )?;

        require_non_empty(
            "chain_anchor.wallets.anchor.address",
            &self.chain_anchor.wallets.anchor.address,
        )?;
        require_non_empty(
            "chain_anchor.wallets.anchor.private_key_env",
            &self.chain_anchor.wallets.anchor.private_key_env,
        )?;
        require_non_empty(
            "chain_anchor.wallets.deployer.address",
            &self.chain_anchor.wallets.deployer.address,
        )?;
        require_non_empty(
            "chain_anchor.wallets.deployer.private_key_env",
            &self.chain_anchor.wallets.deployer.private_key_env,
        )?;
        require_non_empty(
            "chain_anchor.wallets.automation.address",
            &self.chain_anchor.wallets.automation.address,
        )?;
        require_non_empty(
            "chain_anchor.wallets.automation.private_key_env",
            &self.chain_anchor.wallets.automation.private_key_env,
        )?;

        if !self
            .chain_anchor
            .networks
            .contains_key(self.chain_anchor.default_network.as_str())
        {
            return Err(ConfigError::Validation {
                field: "chain_anchor.default_network",
                reason: "must exist in chain_anchor.networks".to_string(),
            });
        }
        for (key, network) in &self.chain_anchor.networks {
            if network.chain_id == 0 {
                return Err(ConfigError::Validation {
                    field: "chain_anchor.networks.chain_id",
                    reason: format!("network '{key}' chain_id must be greater than 0"),
                });
            }
            if network.rpc_url.trim().is_empty() {
                return Err(ConfigError::Validation {
                    field: "chain_anchor.networks.rpc_url",
                    reason: format!("network '{key}' rpc_url must not be empty"),
                });
            }
            if network.finality_confirmations == 0 {
                return Err(ConfigError::Validation {
                    field: "chain_anchor.networks.finality_confirmations",
                    reason: format!(
                        "network '{key}' finality_confirmations must be greater than 0"
                    ),
                });
            }
        }

        require_non_empty(
            "chain_anchor.salt_manager.root_key_env",
            &self.chain_anchor.salt_manager.root_key_env,
        )?;
        require_non_empty(
            "chain_anchor.salt_manager.asset_salt_env",
            &self.chain_anchor.salt_manager.asset_salt_env,
        )?;
        require_non_empty(
            "chain_anchor.salt_manager.version_salt_env",
            &self.chain_anchor.salt_manager.version_salt_env,
        )?;
        require_non_empty(
            "chain_anchor.salt_manager.quality_salt_env",
            &self.chain_anchor.salt_manager.quality_salt_env,
        )?;
        require_non_empty(
            "chain_anchor.salt_manager.license_salt_env",
            &self.chain_anchor.salt_manager.license_salt_env,
        )?;
        require_non_empty(
            "chain_anchor.salt_manager.grant_salt_env",
            &self.chain_anchor.salt_manager.grant_salt_env,
        )?;
        require_non_empty(
            "chain_anchor.salt_manager.delivery_salt_env",
            &self.chain_anchor.salt_manager.delivery_salt_env,
        )?;
        require_non_empty(
            "chain_anchor.salt_manager.usage_salt_env",
            &self.chain_anchor.salt_manager.usage_salt_env,
        )?;
        require_non_empty(
            "chain_anchor.salt_manager.audit_salt_env",
            &self.chain_anchor.salt_manager.audit_salt_env,
        )?;

        require_non_empty("chain_contracts.registry", &self.chain_contracts.registry)?;
        require_non_empty(
            "chain_contracts.data_asset_certificate",
            &self.chain_contracts.data_asset_certificate,
        )?;
        require_non_empty(
            "chain_contracts.data_version_registry",
            &self.chain_contracts.data_version_registry,
        )?;
        require_non_empty(
            "chain_contracts.quality_profile_registry",
            &self.chain_contracts.quality_profile_registry,
        )?;
        require_non_empty(
            "chain_contracts.license_proof_registry",
            &self.chain_contracts.license_proof_registry,
        )?;
        require_non_empty(
            "chain_contracts.access_grant_proof_registry",
            &self.chain_contracts.access_grant_proof_registry,
        )?;
        require_non_empty(
            "chain_contracts.delivery_proof_registry",
            &self.chain_contracts.delivery_proof_registry,
        )?;
        require_non_empty(
            "chain_contracts.usage_merkle_anchor",
            &self.chain_contracts.usage_merkle_anchor,
        )?;
        require_non_empty(
            "chain_contracts.contract_automation_executor",
            &self.chain_contracts.contract_automation_executor,
        )?;
        require_non_empty(
            "chain_contracts.dispute_evidence_registry",
            &self.chain_contracts.dispute_evidence_registry,
        )?;

        require_positive_u64(
            "security.jwt_access_token_ttl_seconds",
            self.security.jwt_access_token_ttl_seconds,
        )?;
        require_positive_u64(
            "security.jwt_refresh_token_ttl_seconds",
            self.security.jwt_refresh_token_ttl_seconds,
        )?;
        require_non_empty("logging.rust_log", &self.logging.rust_log)?;
        require_non_empty("logging.file.dir", &self.logging.file.dir)?;
        require_non_empty("logging.file.prefix", &self.logging.file.prefix)?;

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use config::{File, FileFormat};

    use super::{AppConfig, AppEnv, LogFormat, LogOutput, LogRotation};
    use crate::errors::ConfigError;

    fn load_from_overrides(pairs: &[(&str, &str)]) -> Result<AppConfig, ConfigError> {
        let mut builder = AppConfig::base_builder()?;
        builder = builder.add_source(File::from_str(TEST_SECRETS_TOML, FileFormat::Toml));
        for (key, value) in pairs {
            builder = builder
                .set_override(*key, *value)
                .map_err(ConfigError::Build)?;
        }
        let settings = builder.build().map_err(ConfigError::Build)?;
        AppConfig::from_settings(settings)
    }

    struct EnvVarGuard {
        old_values: HashMap<String, Option<String>>,
    }

    impl EnvVarGuard {
        fn set(pairs: &[(&str, &str)]) -> Self {
            let mut old_values = HashMap::new();
            for (k, v) in pairs {
                if !old_values.contains_key(*k) {
                    old_values.insert((*k).to_string(), std::env::var(k).ok());
                }
                // SAFETY: test-only process-local env mutation, restored in Drop.
                unsafe { std::env::set_var(k, v) };
            }
            Self { old_values }
        }
    }

    impl Drop for EnvVarGuard {
        fn drop(&mut self) {
            for (k, old) in self.old_values.drain() {
                match old {
                    // SAFETY: test-only process-local env mutation rollback.
                    Some(v) => unsafe { std::env::set_var(&k, v) },
                    // SAFETY: test-only process-local env mutation rollback.
                    None => unsafe { std::env::remove_var(&k) },
                }
            }
        }
    }

    #[test]
    fn uses_logging_defaults() {
        let cfg = load_from_overrides(&[]).expect("defaults should load");

        assert_eq!(cfg.app.app_env, AppEnv::Local);
        assert_eq!(cfg.logging.log_format, LogFormat::Pretty);
        assert_eq!(cfg.logging.log_output, LogOutput::Stdout);
        assert_eq!(cfg.logging.file.rotation, LogRotation::Daily);
        assert!(cfg.logging.file.non_blocking);
        assert_eq!(
            cfg.logging.rust_log,
            "info,tower_http=info,hyper=warn,h2=warn"
        );
    }

    #[test]
    fn parses_logging_enums() {
        let cfg = load_from_overrides(&[
            ("logging.log_format", "compact"),
            ("logging.log_output", "both"),
            ("logging.file.rotation", "hourly"),
        ])
        .expect("enum parsing should work");

        assert_eq!(cfg.logging.log_format, LogFormat::Compact);
        assert_eq!(cfg.logging.log_output, LogOutput::Both);
        assert_eq!(cfg.logging.file.rotation, LogRotation::Hourly);
    }

    #[test]
    fn fails_for_invalid_ip_addr() {
        let err = load_from_overrides(&[("http.host", "not-an-ip")]).expect_err("invalid ip");
        match err {
            ConfigError::Deserialize(_) => {}
            other => panic!("unexpected error type: {other:?}"),
        }
    }

    #[test]
    fn fails_for_invalid_trusted_proxy_cidr() {
        let base = AppConfig::base_builder().expect("base builder");
        let settings = base
            .add_source(File::from_str(TEST_SECRETS_TOML, FileFormat::Toml))
            .add_source(File::from_str(
                r#"
                [http]
                trusted_proxy_cidrs = ["bad-cidr"]
                "#,
                FileFormat::Toml,
            ))
            .build()
            .expect("settings should build");
        let err = AppConfig::from_settings(settings).expect_err("invalid cidr should fail");
        match err {
            ConfigError::Validation { field, .. } => {
                assert_eq!(field, "http.trusted_proxy_cidrs");
            }
            other => panic!("unexpected error type: {other:?}"),
        }
    }

    const TEST_SECRETS_TOML: &str = r#"
[auth]
hmac_secret = "test-hmac"
jwt_secret = "test-jwt"
bootstrap_admin_username = "test-admin"
bootstrap_admin_email = "admin@test.internal"
bootstrap_admin_display_name = "Test Admin"
bootstrap_admin_password = "test-password"
[mail]
channel = "mailpit"
template_dir = "templates/mail"
timeout_seconds = 10
[mail.mailpit]
smtp_host = "localhost"
smtp_port = 1025
smtp_security = "smtp"
smtp_username = ""
smtp_password = ""
from_email = "noreply@test.internal"
from_name = "Test Local"
http_base_url = "http://localhost:8025"
[mail.external_smtp]
provider = "qq"
host = "smtp.qq.com"
port = 587
security = "starttls"
username = "test-mail-user"
password = "test-mail-pass"
from_email = "noreply@test.internal"
from_name = "Test External"
[license.token]
pepper = "test-license-token-pepper"
"#;

    #[test]
    fn later_toml_sources_override_earlier_sources() {
        let base = AppConfig::base_builder().expect("base builder");
        let settings = base
            .add_source(File::from_str(TEST_SECRETS_TOML, FileFormat::Toml))
            .add_source(File::from_str("http.port = 8080", FileFormat::Toml))
            .add_source(File::from_str("http.port = 18080", FileFormat::Toml))
            .build()
            .expect("settings should build");

        let cfg = AppConfig::from_settings(settings).expect("config should deserialize");
        assert_eq!(cfg.http.port, 18080);
    }

    #[test]
    fn parses_redis_cleanup_patterns_from_toml() {
        let base = AppConfig::base_builder().expect("base builder");
        let settings = base
            .add_source(File::from_str(TEST_SECRETS_TOML, FileFormat::Toml))
            .add_source(File::from_str(
                r#"
                [redis]
                cleanup_patterns = ["auth:captcha:*", "!*"]
                "#,
                FileFormat::Toml,
            ))
            .build()
            .expect("settings should build");

        let cfg = AppConfig::from_settings(settings).expect("config should deserialize");
        assert_eq!(
            cfg.redis.cleanup_patterns,
            vec!["auth:captcha:*".to_string(), "!*".to_string()]
        );
    }

    #[test]
    fn applies_payment_legacy_env_overrides() {
        let _env_guard = EnvVarGuard::set(&[
            ("PAYMENT_ENABLE_OUTBOX", "false"),
            ("PAYMENT_ENABLE_AUDIT_LOG", "false"),
            ("MOCK_PAYMENT_METHOD", "mock_gateway"),
            ("MOCK_BUYER_DEFAULT_BALANCE", "999.99"),
        ]);

        let mut builder = AppConfig::base_builder().expect("base builder");
        builder = AppConfig::apply_legacy_env_overrides(builder).expect("env overrides apply");
        builder = builder.add_source(File::from_str(TEST_SECRETS_TOML, FileFormat::Toml));
        let settings = builder.build().expect("settings should build");
        let cfg = AppConfig::from_settings(settings).expect("config should deserialize");

        assert!(!cfg.payment.enable_outbox);
        assert!(!cfg.payment.enable_audit_log);
        assert_eq!(cfg.payment.mock.method, "mock_gateway");
        assert_eq!(cfg.payment.mock.buyer_default_balance, "999.99");
    }

    #[test]
    fn applies_worker_maintenance_legacy_env_overrides() {
        let _env_guard = EnvVarGuard::set(&[
            ("WORKER_MAINTENANCE_ENABLED", "false"),
            ("WORKER_ORDER_TIMEOUT_ENABLED", "true"),
            ("WORKER_ORDER_TIMEOUT_INTERVAL_MS", "2500"),
            ("WORKER_ORDER_TIMEOUT_BATCH_SIZE", "42"),
            ("WORKER_ORDER_TIMEOUT_ITERATION_TIMEOUT_MS", "3333"),
            ("WORKER_PAYMENT_RECONCILE_ENABLED", "true"),
            ("WORKER_PAYMENT_RECONCILE_INTERVAL_MS", "4500"),
            ("WORKER_PAYMENT_RECONCILE_BATCH_SIZE", "77"),
            ("WORKER_PAYMENT_RECONCILE_ITERATION_TIMEOUT_MS", "8888"),
        ]);

        let mut builder = AppConfig::base_builder().expect("base builder");
        builder = AppConfig::apply_legacy_env_overrides(builder).expect("env overrides apply");
        builder = builder.add_source(File::from_str(TEST_SECRETS_TOML, FileFormat::Toml));
        let settings = builder.build().expect("settings should build");
        let cfg = AppConfig::from_settings(settings).expect("config should deserialize");

        assert!(!cfg.worker.maintenance.enabled);
        assert!(cfg.worker.maintenance.order_timeout.enabled);
        assert_eq!(cfg.worker.maintenance.order_timeout.interval_ms, 2500);
        assert_eq!(cfg.worker.maintenance.order_timeout.batch_size, 42);
        assert_eq!(
            cfg.worker.maintenance.order_timeout.iteration_timeout_ms,
            3333
        );
        assert!(cfg.worker.maintenance.payment_reconcile.enabled);
        assert_eq!(cfg.worker.maintenance.payment_reconcile.interval_ms, 4500);
        assert_eq!(cfg.worker.maintenance.payment_reconcile.batch_size, 77);
        assert_eq!(
            cfg.worker
                .maintenance
                .payment_reconcile
                .iteration_timeout_ms,
            8888
        );
    }
}
