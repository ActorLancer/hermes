use serde::{Deserialize, Deserializer};
use std::str::FromStr;
use tracing::Level;

use super::AppEnv;

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum LogFormat {
    Pretty,
    Json,
    Compact,
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum LogOutput {
    Stdout,
    File,
    Both,
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum LogRotation {
    // 从不轮转，日志文件持续写入同一个文件，不自动创建新文件
    Never,
    // 每分钟轮转，每分钟创建一个新的日志文件
    Minutely,
    Hourly,
    Daily,
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
pub struct LogFileConfig {
    // 日志文件存储路径
    pub dir: String,
    // 日志文件名的前缀
    pub prefix: String,
    // 日志轮转策略
    pub rotation: LogRotation,
    // 启用非阻塞日志写入
    pub non_blocking: bool,
}

// 日志相关配置
#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
pub struct LoggingConfig {
    // 应用名称，用于日志标识
    pub app_name: String,
    pub app_version: String,
    pub environment: AppEnv,
    // 用于控制特定模块的日志级别
    pub rust_log: String,
    // 全局日志级别
    #[serde(deserialize_with = "deserialize_level")]
    pub log_level: Level,
    // 日志格式
    pub log_format: LogFormat,
    // 日志输出目标
    pub log_output: LogOutput,
    // 日志文件配置
    pub file: LogFileConfig,
    // 时区，用于日志文件轮转时的时间戳
    #[serde(default = "default_timezone")]
    pub timezone: String,
}

fn default_timezone() -> String {
    "Asia/Shanghai".to_string()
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
