mod submodels;
mod validator;

use std::{
    env, fs,
    io::ErrorKind,
    path::{Path, PathBuf},
};

use config::{Config, ConfigBuilder, Environment, File};
use serde::Deserialize;

use crate::errors::ConfigError;
pub use submodels::*;
use validator::{require_non_empty, require_port, require_positive_u64};

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
pub struct AppConfig {
    pub app: AppMetaConfig,
    pub http: HttpConfig,
    pub database: DatabaseConfig,
    pub redis: RedisConfig,
    pub nats: NatsConfig,
    pub storage: StorageConfig,
    pub smtp: SmtpConfig,
    pub chain: ChainConfig,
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
            .set_default("app.app_name", "hermes-backend")
            .map_err(ConfigError::Build)?
            .set_default("app.app_env", "development")
            .map_err(ConfigError::Build)?
            .set_default("app.tz", "Asia/Shanghai")
            .map_err(ConfigError::Build)?
            .set_default("http.host", "127.0.0.1")
            .map_err(ConfigError::Build)?
            .set_default("http.port", 8080)
            .map_err(ConfigError::Build)?
            .set_default("http.api_base_url", "http://localhost:8080")
            .map_err(ConfigError::Build)?
            .set_default("http.frontend_base_url", "http://localhost:3000")
            .map_err(ConfigError::Build)?
            .set_default(
                "database.url",
                "postgres://postgres:postgres@localhost:15432/data_trading",
            )
            .map_err(ConfigError::Build)?
            .set_default("database.postgres_db", "data_trading")
            .map_err(ConfigError::Build)?
            .set_default("database.postgres_user", "postgres")
            .map_err(ConfigError::Build)?
            .set_default("database.postgres_password", "postgres")
            .map_err(ConfigError::Build)?
            .set_default("database.postgres_host_port", 15432)
            .map_err(ConfigError::Build)?
            .set_default("redis.url", "redis://:redis@localhost:16379")
            .map_err(ConfigError::Build)?
            .set_default("redis.password", "redis")
            .map_err(ConfigError::Build)?
            .set_default("redis.host_port", 16379)
            .map_err(ConfigError::Build)?
            .set_default("nats.url", "nats://localhost:14222")
            .map_err(ConfigError::Build)?
            .set_default("nats.host_port", 14222)
            .map_err(ConfigError::Build)?
            .set_default("nats.monitor_host_port", 18222)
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
            .set_default("smtp.mailpit_smtp_host_port", 1025)
            .map_err(ConfigError::Build)?
            .set_default("smtp.mailpit_web_host_port", 8025)
            .map_err(ConfigError::Build)?
            .set_default("smtp.smtp_host", "localhost")
            .map_err(ConfigError::Build)?
            .set_default("smtp.smtp_port", 1025)
            .map_err(ConfigError::Build)?
            .set_default("smtp.smtp_username", "")
            .map_err(ConfigError::Build)?
            .set_default("smtp.smtp_password", "")
            .map_err(ConfigError::Build)?
            .set_default("smtp.smtp_from", "no-reply@datatrading.local")
            .map_err(ConfigError::Build)?
            .set_default("chain.anvil_chain_id", 31337)
            .map_err(ConfigError::Build)?
            .set_default("chain.anvil_host_port", 8545)
            .map_err(ConfigError::Build)?
            .set_default("chain.evm_rpc_url", "http://localhost:8545")
            .map_err(ConfigError::Build)?
            .set_default("chain.evm_chain_id", 31337)
            .map_err(ConfigError::Build)?
            .set_default("security.jwt_access_token_ttl_seconds", 900)
            .map_err(ConfigError::Build)?
            .set_default("security.jwt_refresh_token_ttl_seconds", 2592000)
            .map_err(ConfigError::Build)?
            .set_default("security.jwt_secret", "dev-only-change-me-please")
            .map_err(ConfigError::Build)?
            .set_default(
                "security.password_pepper",
                "dev-only-password-pepper-change-me",
            )
            .map_err(ConfigError::Build)?
            .set_default("logging.log_level", "INFO")
            .map_err(ConfigError::Build)?
            .set_default("logging.log_format", "pretty")
            .map_err(ConfigError::Build)?;

        Ok(builder)
    }

    fn add_config_dir_sources(
        mut builder: ConfigBuilder<config::builder::DefaultState>,
    ) -> Result<ConfigBuilder<config::builder::DefaultState>, ConfigError> {
        let config_dir = env::var("APP_CONFIG_DIR").unwrap_or_else(|_| "config".to_string());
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
        builder = override_if_set(builder, "APP_ENV", "app.app_env")?;
        builder = override_if_set(builder, "APP_HOST", "http.host")?;
        builder = override_if_set(builder, "APP_PORT", "http.port")?;
        builder = override_if_set(builder, "API_BASE_URL", "http.api_base_url")?;
        builder = override_if_set(builder, "FRONTEND_BASE_URL", "http.frontend_base_url")?;

        builder = override_if_set(builder, "POSTGRES_DB", "database.postgres_db")?;
        builder = override_if_set(builder, "POSTGRES_USER", "database.postgres_user")?;
        builder = override_if_set(builder, "POSTGRES_PASSWORD", "database.postgres_password")?;
        builder = override_if_set(builder, "POSTGRES_HOST_PORT", "database.postgres_host_port")?;
        builder = override_if_set(builder, "DATABASE_URL", "database.url")?;

        builder = override_if_set(builder, "REDIS_PASSWORD", "redis.password")?;
        builder = override_if_set(builder, "REDIS_HOST_PORT", "redis.host_port")?;
        builder = override_if_set(builder, "REDIS_URL", "redis.url")?;

        builder = override_if_set(builder, "NATS_HOST_PORT", "nats.host_port")?;
        builder = override_if_set(builder, "NATS_MONITOR_HOST_PORT", "nats.monitor_host_port")?;
        builder = override_if_set(builder, "NATS_URL", "nats.url")?;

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

        builder = override_if_set(
            builder,
            "MAILPIT_SMTP_HOST_PORT",
            "smtp.mailpit_smtp_host_port",
        )?;
        builder = override_if_set(
            builder,
            "MAILPIT_WEB_HOST_PORT",
            "smtp.mailpit_web_host_port",
        )?;
        builder = override_if_set(builder, "SMTP_HOST", "smtp.smtp_host")?;
        builder = override_if_set(builder, "SMTP_PORT", "smtp.smtp_port")?;
        builder = override_if_set(builder, "SMTP_USERNAME", "smtp.smtp_username")?;
        builder = override_if_set(builder, "SMTP_PASSWORD", "smtp.smtp_password")?;
        builder = override_if_set(builder, "SMTP_FROM", "smtp.smtp_from")?;

        builder = override_if_set(builder, "ANVIL_CHAIN_ID", "chain.anvil_chain_id")?;
        builder = override_if_set(builder, "ANVIL_HOST_PORT", "chain.anvil_host_port")?;
        builder = override_if_set(builder, "EVM_RPC_URL", "chain.evm_rpc_url")?;
        builder = override_if_set(builder, "EVM_CHAIN_ID", "chain.evm_chain_id")?;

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
        builder = override_if_set(builder, "JWT_SECRET", "security.jwt_secret")?;
        builder = override_if_set(builder, "PASSWORD_PEPPER", "security.password_pepper")?;

        if let Ok(v) = env::var("RUST_LOG") {
            let level = v
                .split(',')
                .next()
                .map(str::trim)
                .filter(|item| !item.is_empty())
                .unwrap_or("info");
            builder = builder
                .set_override("logging.log_level", level)
                .map_err(ConfigError::Build)?;
        }
        builder = override_if_set(builder, "LOG_FORMAT", "logging.log_format")?;

        Ok(builder)
    }

    fn from_settings(settings: Config) -> Result<Self, ConfigError> {
        let parsed: Self = settings
            .try_deserialize()
            .map_err(ConfigError::Deserialize)?;
        parsed.validate()?;
        Ok(parsed)
    }

    fn validate(&self) -> Result<(), ConfigError> {
        require_non_empty("app.app_name", &self.app.app_name)?;
        require_non_empty("app.tz", &self.app.tz)?;

        require_port("http.port", self.http.port)?;
        require_non_empty("http.api_base_url", &self.http.api_base_url)?;
        require_non_empty("http.frontend_base_url", &self.http.frontend_base_url)?;

        require_non_empty("database.url", &self.database.url)?;
        require_non_empty("database.postgres_db", &self.database.postgres_db)?;
        require_non_empty("database.postgres_user", &self.database.postgres_user)?;
        require_non_empty(
            "database.postgres_password",
            &self.database.postgres_password,
        )?;
        require_port(
            "database.postgres_host_port",
            self.database.postgres_host_port,
        )?;

        require_non_empty("redis.url", &self.redis.url)?;
        require_non_empty("redis.password", &self.redis.password)?;
        require_port("redis.host_port", self.redis.host_port)?;

        require_non_empty("nats.url", &self.nats.url)?;
        require_port("nats.host_port", self.nats.host_port)?;
        require_port("nats.monitor_host_port", self.nats.monitor_host_port)?;

        require_non_empty("storage.minio_root_user", &self.storage.minio_root_user)?;
        require_non_empty(
            "storage.minio_root_password",
            &self.storage.minio_root_password,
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
        require_non_empty("storage.s3.secret_key", &self.storage.s3.secret_key)?;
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

        require_port(
            "smtp.mailpit_smtp_host_port",
            self.smtp.mailpit_smtp_host_port,
        )?;
        require_port(
            "smtp.mailpit_web_host_port",
            self.smtp.mailpit_web_host_port,
        )?;
        require_non_empty("smtp.smtp_host", &self.smtp.smtp_host)?;
        require_port("smtp.smtp_port", self.smtp.smtp_port)?;
        require_non_empty("smtp.smtp_from", &self.smtp.smtp_from)?;

        require_positive_u64("chain.anvil_chain_id", self.chain.anvil_chain_id)?;
        require_port("chain.anvil_host_port", self.chain.anvil_host_port)?;
        require_non_empty("chain.evm_rpc_url", &self.chain.evm_rpc_url)?;
        require_positive_u64("chain.evm_chain_id", self.chain.evm_chain_id)?;

        require_positive_u64(
            "security.jwt_access_token_ttl_seconds",
            self.security.jwt_access_token_ttl_seconds,
        )?;
        require_positive_u64(
            "security.jwt_refresh_token_ttl_seconds",
            self.security.jwt_refresh_token_ttl_seconds,
        )?;
        require_non_empty("security.jwt_secret", &self.security.jwt_secret)?;
        require_non_empty("security.password_pepper", &self.security.password_pepper)?;

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{AppConfig, AppEnv, LogFormat};
    use crate::errors::ConfigError;

    fn load_from_overrides(pairs: &[(&str, &str)]) -> Result<AppConfig, ConfigError> {
        let mut builder = AppConfig::base_builder()?;
        for (key, value) in pairs {
            builder = builder
                .set_override(*key, *value)
                .map_err(ConfigError::Build)?;
        }
        let settings = builder.build().map_err(ConfigError::Build)?;
        AppConfig::from_settings(settings)
    }

    #[test]
    fn uses_module_defaults() {
        let cfg = load_from_overrides(&[]).expect("defaults should load");
        assert_eq!(cfg.app.app_env, AppEnv::Development);
        assert_eq!(cfg.http.port, 8080);
        assert_eq!(cfg.database.postgres_host_port, 15432);
        assert_eq!(cfg.redis.host_port, 16379);
        assert_eq!(cfg.logging.log_format, LogFormat::Pretty);
    }

    #[test]
    fn applies_nested_overrides() {
        let cfg = load_from_overrides(&[
            ("http.host", "0.0.0.0"),
            ("http.port", "18080"),
            ("database.url", "postgres://x:y@localhost:9999/db"),
            ("logging.log_level", "debug"),
        ])
        .expect("nested override should work");

        assert_eq!(cfg.http.port, 18080);
        assert_eq!(cfg.database.url, "postgres://x:y@localhost:9999/db");
        assert_eq!(cfg.logging.log_level, tracing::Level::DEBUG);
    }

    #[test]
    fn fails_for_invalid_ip_addr() {
        let err = load_from_overrides(&[("http.host", "not-an-ip")]).expect_err("invalid ip");
        match err {
            ConfigError::Deserialize(_) => {}
            other => panic!("unexpected error type: {other:?}"),
        }
    }
}
