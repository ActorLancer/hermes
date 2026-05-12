use secrecy::SecretString;
use serde::Deserialize;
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
    pub api_base_url: String,
    pub frontend_base_url: String,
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
    pub required: bool,
    pub url: SecretString,
    pub max_connections: usize,
    pub connect_timeout_secs: u64,
    pub command_timeout_secs: u64,
    pub pool_timeout_secs: u64,
    pub key_prefix: String,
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
