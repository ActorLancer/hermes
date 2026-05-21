//! 日志观测初始化
//!
//! 初始化用用的日志和追踪系统，支持多种日志格式、输出目标和时区

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;

use chrono::{Offset, Utc};
use chrono_tz::Tz;
use time::{UtcOffset, format_description::well_known::Rfc3339};
use tracing_appender_localtime::{
    non_blocking, non_blocking::WorkerGuard, rolling, rolling::RollingFileAppender,
};
use tracing_error::ErrorLayer;
use tracing_subscriber::{
    EnvFilter,
    filter::LevelFilter,
    fmt::{self, time::OffsetTime},
    layer::SubscriberExt,
};

use crate::{
    config::{LogFormat, LogOutput, LogRotation, LoggingConfig},
    error::ObservabilityError,
};

pub struct ObservabilityGuard {
    _file_guard: Option<WorkerGuard>,
}

impl ObservabilityGuard {
    pub fn empty() -> Self {
        Self { _file_guard: None }
    }
}

pub fn init_observability(config: LoggingConfig) -> Result<ObservabilityGuard, ObservabilityError> {
    let env_filter = build_env_filter(&config.rust_log, config.log_level);

    match config.log_output {
        LogOutput::Stdout => {
            init_stdout_subscriber(&config, env_filter)?;
            Ok(ObservabilityGuard::empty())
        }
        LogOutput::File => {
            if let Ok(guard) = init_file_mode(&config, env_filter.clone()) {
                return Ok(guard);
            }
            eprintln!(
                "WARN: file logging init failed; falling back to stdout. Check log dir permissions and ownership."
            );
            init_stdout_subscriber(&config, env_filter)?;
            Ok(ObservabilityGuard::empty())
        }
        LogOutput::Both => {
            if let Ok(guard) = init_both_mode(&config, env_filter.clone()) {
                return Ok(guard);
            }
            eprintln!("WARN: file logging init failed in both mode; falling back to stdout-only.");
            init_stdout_subscriber(&config, env_filter)?;
            Ok(ObservabilityGuard::empty())
        }
    }
}

fn build_env_filter(raw: &str, level: tracing::Level) -> EnvFilter {
    let base = EnvFilter::try_new(raw)
        .unwrap_or_else(|_| EnvFilter::new("info,tower_http=info,hyper=warn,h2=warn"));
    base.add_directive(LevelFilter::from_level(level).into())
}

// 时区解析，返回时区偏移量
fn resolve_timezone_offset(timezone: &str) -> Result<UtcOffset, ObservabilityError> {
    // 解析时区字符串为 Tz 类型
    let tz: Tz = timezone
        .parse()
        .map_err(|_| ObservabilityError::InvalidTimezone {
            timezone: timezone.to_string(),
        })?;

    // 获取 UTC 时间并转换为指定时区，计算与 UTC 的偏移量
    let offset_seconds = Utc::now()
        .with_timezone(&tz)
        .offset()
        .fix()
        .local_minus_utc();

    // 将偏移量转换为 UtcOffset 类型，失败则返回错误
    UtcOffset::from_whole_seconds(offset_seconds).map_err(|_| {
        ObservabilityError::InvalidTimezoneOffset {
            timezone: timezone.to_string(),
            seconds: offset_seconds,
        }
    })
}

// 创建一个带时区的日志时间戳格式化器
fn make_timer(config: &LoggingConfig) -> Result<OffsetTime<Rfc3339>, ObservabilityError> {
    let offset = resolve_timezone_offset(&config.timezone)?;
    Ok(OffsetTime::new(offset, Rfc3339)) // OffsetTime<Rfc3339> - 使用 RFC3339 格式的时间戳，包含时区信息
}

// 设置文件轮转时区
//
// 设置系统 `TZ` 环境变量，影响文件轮转的时间计算
fn apply_timezone_for_file_rotation(config: &LoggingConfig) {
    #[cfg(unix)]
    unsafe {
        // SAFETY: called once during process startup before background workers are launched.
        std::env::set_var("TZ", &config.timezone);
    }

    // Non-Unix platforms keep process env untouched for safer log rotation behavior.
    #[cfg(not(unix))]
    let _ = config;
}

// 构建文件日志写入器
fn build_file_appender(config: &LoggingConfig) -> Result<RollingFileAppender, ObservabilityError> {
    // 创建日志目录
    let log_dir = Path::new(&config.file.dir);
    std::fs::create_dir_all(log_dir).map_err(|source| ObservabilityError::CreateLogDir {
        path: config.file.dir.clone(),
        source,
    })?;

    // 应用时区设置
    apply_timezone_for_file_rotation(config);

    // 根据轮转策略创建文件追加器
    let appender = catch_unwind(AssertUnwindSafe(|| match config.file.rotation {
        LogRotation::Never => rolling::never(log_dir, &config.file.prefix),
        LogRotation::Minutely => rolling::minutely(log_dir, &config.file.prefix),
        LogRotation::Hourly => rolling::hourly(log_dir, &config.file.prefix),
        LogRotation::Daily => rolling::daily(log_dir, &config.file.prefix),
    }))
    .map_err(|payload| ObservabilityError::CreateLogFilePanic {
        path: config.file.dir.clone(),
        reason: panic_payload_to_string(payload),
    })?;

    Ok(appender)
}

fn panic_payload_to_string(payload: Box<dyn std::any::Any + Send + 'static>) -> String {
    if let Some(msg) = payload.downcast_ref::<&str>() {
        return (*msg).to_string();
    }
    if let Some(msg) = payload.downcast_ref::<String>() {
        return msg.clone();
    }
    "unknown panic payload".to_string()
}

// 标准输出日志初始化
//
// 订阅日志事件并将其输出到标准输出，使用指定的日志格式和时区
fn init_stdout_subscriber(
    config: &LoggingConfig,
    env_filter: EnvFilter,
) -> Result<(), ObservabilityError> {
    // 创建时区感知的时间格式化器
    let timer = make_timer(config)?;

    // 根据日志格式选择 Pretty / Json / Compact
    match config.log_format {
        LogFormat::Pretty => tracing::subscriber::set_global_default(
            tracing_subscriber::registry()
                .with(env_filter) // 控制哪些模块输出哪些级别的日志
                .with(ErrorLayer::default()) // 捕获错误和 panic 信息并输出到日志
                .with(
                    // 格式化层
                    fmt::layer()
                        .pretty() // 彩色、人类可读
                        .with_timer(timer) // 使用自定义时间戳格式
                        .with_writer(std::io::stdout),
                ),
        )?,
        LogFormat::Json => tracing::subscriber::set_global_default(
            tracing_subscriber::registry()
                .with(env_filter)
                .with(ErrorLayer::default())
                .with(
                    fmt::layer()
                        .json() // 机器可读的 JSON
                        .with_timer(timer)
                        .with_writer(std::io::stdout),
                ),
        )?,
        LogFormat::Compact => tracing::subscriber::set_global_default(
            tracing_subscriber::registry()
                .with(env_filter)
                .with(ErrorLayer::default())
                .with(
                    fmt::layer()
                        .compact() // 紧凑格式
                        .with_timer(timer)
                        .with_writer(std::io::stdout),
                ),
        )?,
    }

    Ok(())
}

// 文件模式日志初始化
//
// 订阅日志事件并将其输出到文件，使用指定的日志格式和时区
fn init_file_mode(
    config: &LoggingConfig,
    env_filter: EnvFilter,
) -> Result<ObservabilityGuard, ObservabilityError> {
    let appender = build_file_appender(config)?;
    let timer = make_timer(config)?;

    if config.file.non_blocking {
        let (writer, guard) = non_blocking(appender);
        match config.log_format {
            LogFormat::Pretty => tracing::subscriber::set_global_default(
                tracing_subscriber::registry()
                    .with(env_filter)
                    .with(ErrorLayer::default())
                    .with(fmt::layer().pretty().with_timer(timer).with_writer(writer)),
            )?,
            LogFormat::Json => tracing::subscriber::set_global_default(
                tracing_subscriber::registry()
                    .with(env_filter)
                    .with(ErrorLayer::default())
                    .with(fmt::layer().json().with_timer(timer).with_writer(writer)),
            )?,
            LogFormat::Compact => tracing::subscriber::set_global_default(
                tracing_subscriber::registry()
                    .with(env_filter)
                    .with(ErrorLayer::default())
                    .with(fmt::layer().compact().with_timer(timer).with_writer(writer)),
            )?,
        }

        // guard 必须保存在 `ObservabilityGuard` 中，确保进程退出前刷新日志
        Ok(ObservabilityGuard {
            _file_guard: Some(guard),
        })
    } else {
        match config.log_format {
            LogFormat::Pretty => tracing::subscriber::set_global_default(
                tracing_subscriber::registry()
                    .with(env_filter)
                    .with(ErrorLayer::default())
                    .with(
                        fmt::layer()
                            .pretty()
                            .with_timer(timer)
                            .with_writer(appender),
                    ),
            )?,
            LogFormat::Json => tracing::subscriber::set_global_default(
                tracing_subscriber::registry()
                    .with(env_filter)
                    .with(ErrorLayer::default())
                    .with(fmt::layer().json().with_timer(timer).with_writer(appender)),
            )?,
            LogFormat::Compact => tracing::subscriber::set_global_default(
                tracing_subscriber::registry()
                    .with(env_filter)
                    .with(ErrorLayer::default())
                    .with(
                        fmt::layer()
                            .compact()
                            .with_timer(timer)
                            .with_writer(appender),
                    ),
            )?,
        }

        Ok(ObservabilityGuard::empty())
    }
}

fn init_both_mode(
    config: &LoggingConfig,
    env_filter: EnvFilter,
) -> Result<ObservabilityGuard, ObservabilityError> {
    let appender = build_file_appender(config)?;
    let timer = make_timer(config)?;

    if config.file.non_blocking {
        let (writer, guard) = non_blocking(appender);
        match config.log_format {
            LogFormat::Pretty => tracing::subscriber::set_global_default(
                tracing_subscriber::registry()
                    .with(env_filter)
                    .with(ErrorLayer::default())
                    .with(
                        fmt::layer()
                            .pretty()
                            .with_timer(timer.clone())
                            .with_writer(std::io::stdout),
                    )
                    .with(fmt::layer().pretty().with_timer(timer).with_writer(writer)),
            )?,
            LogFormat::Json => tracing::subscriber::set_global_default(
                tracing_subscriber::registry()
                    .with(env_filter)
                    .with(ErrorLayer::default())
                    .with(
                        fmt::layer()
                            .json()
                            .with_timer(timer.clone())
                            .with_writer(std::io::stdout),
                    )
                    .with(fmt::layer().json().with_timer(timer).with_writer(writer)),
            )?,
            LogFormat::Compact => tracing::subscriber::set_global_default(
                tracing_subscriber::registry()
                    .with(env_filter)
                    .with(ErrorLayer::default())
                    .with(
                        fmt::layer()
                            .compact()
                            .with_timer(timer.clone())
                            .with_writer(std::io::stdout),
                    )
                    .with(fmt::layer().compact().with_timer(timer).with_writer(writer)),
            )?,
        }

        Ok(ObservabilityGuard {
            _file_guard: Some(guard),
        })
    } else {
        match config.log_format {
            LogFormat::Pretty => tracing::subscriber::set_global_default(
                tracing_subscriber::registry()
                    .with(env_filter)
                    .with(ErrorLayer::default())
                    .with(
                        fmt::layer()
                            .pretty()
                            .with_timer(timer.clone())
                            .with_writer(std::io::stdout),
                    )
                    .with(
                        fmt::layer()
                            .pretty()
                            .with_timer(timer)
                            .with_writer(appender),
                    ),
            )?,
            LogFormat::Json => tracing::subscriber::set_global_default(
                tracing_subscriber::registry()
                    .with(env_filter)
                    .with(ErrorLayer::default())
                    .with(
                        fmt::layer()
                            .json()
                            .with_timer(timer.clone())
                            .with_writer(std::io::stdout),
                    )
                    .with(fmt::layer().json().with_timer(timer).with_writer(appender)),
            )?,
            LogFormat::Compact => tracing::subscriber::set_global_default(
                tracing_subscriber::registry()
                    .with(env_filter)
                    .with(ErrorLayer::default())
                    .with(
                        fmt::layer()
                            .compact()
                            .with_timer(timer.clone())
                            .with_writer(std::io::stdout),
                    )
                    .with(
                        fmt::layer()
                            .compact()
                            .with_timer(timer)
                            .with_writer(appender),
                    ),
            )?,
        }

        Ok(ObservabilityGuard::empty())
    }
}

#[cfg(test)]
mod tests {
    use super::resolve_timezone_offset;

    #[test]
    fn resolves_asia_shanghai_offset() {
        let offset = resolve_timezone_offset("Asia/Shanghai").expect("timezone should parse");
        assert_eq!(offset.whole_hours(), 8);
    }

    #[test]
    fn rejects_invalid_timezone() {
        let err = resolve_timezone_offset("Asia/ShanghaiXXX").expect_err("must reject");
        assert!(format!("{err}").contains("invalid timezone"));
    }
}
