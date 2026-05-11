use serde::{Deserialize, Deserializer};
use std::{net::IpAddr, str::FromStr};
use tracing::Level;

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AppEnv {
    Local,
    Development,
    Test,
    Staging,
    Production,
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum LogFormat {
    Pretty,
    Json,
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
pub struct AppMetaConfig {
    pub app_name: String,
    pub app_env: AppEnv,
    pub tz: String,
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
pub struct HttpConfig {
    pub host: IpAddr,
    pub port: u16,
    pub api_base_url: String,
    pub frontend_base_url: String,
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
pub struct DatabaseConfig {
    pub url: String,
    pub postgres_db: String,
    pub postgres_user: String,
    pub postgres_password: String,
    pub postgres_host_port: u16,
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
pub struct RedisConfig {
    pub url: String,
    pub password: String,
    pub host_port: u16,
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
pub struct NatsConfig {
    pub url: String,
    pub host_port: u16,
    pub monitor_host_port: u16,
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
pub struct S3Config {
    pub endpoint: String,
    pub region: String,
    pub access_key: String,
    pub secret_key: String,
    pub force_path_style: bool,
    pub bucket_data_assets: String,
    pub bucket_samples: String,
    pub bucket_quality_reports: String,
    pub bucket_exports: String,
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
pub struct StorageConfig {
    pub minio_root_user: String,
    pub minio_root_password: String,
    pub minio_api_host_port: u16,
    pub minio_console_host_port: u16,
    pub s3: S3Config,
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
pub struct SmtpConfig {
    pub mailpit_smtp_host_port: u16,
    pub mailpit_web_host_port: u16,
    pub smtp_host: String,
    pub smtp_port: u16,
    pub smtp_username: String,
    pub smtp_password: String,
    pub smtp_from: String,
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
pub struct ChainConfig {
    pub anvil_chain_id: u64,
    pub anvil_host_port: u16,
    pub evm_rpc_url: String,
    pub evm_chain_id: u64,
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
pub struct SecurityConfig {
    pub jwt_access_token_ttl_seconds: u64,
    pub jwt_refresh_token_ttl_seconds: u64,
    pub jwt_secret: String,
    pub password_pepper: String,
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
pub struct LoggingConfig {
    #[serde(deserialize_with = "deserialize_level")]
    pub log_level: Level,
    pub log_format: LogFormat,
}

fn deserialize_level<'de, D>(deserializer: D) -> Result<Level, D::Error>
where
    D: Deserializer<'de>,
{
    let input = String::deserialize(deserializer)?;
    Level::from_str(input.trim()).map_err(|_| {
        serde::de::Error::custom("invalid log level, expected error|warn|info|debug|trace")
    })
}
