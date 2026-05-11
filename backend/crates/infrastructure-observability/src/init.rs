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
    let env_filter = build_env_filter(&config.rust_log);

    match config.log_output {
        LogOutput::Stdout => {
            init_stdout_subscriber(&config, env_filter)?;
            Ok(ObservabilityGuard::empty())
        }
        LogOutput::File => init_file_mode(&config, env_filter),
        LogOutput::Both => init_both_mode(&config, env_filter),
    }
}

fn build_env_filter(raw: &str) -> EnvFilter {
    EnvFilter::try_new(raw)
        .unwrap_or_else(|_| EnvFilter::new("info,tower_http=info,hyper=warn,h2=warn"))
}

fn resolve_timezone_offset(timezone: &str) -> Result<UtcOffset, ObservabilityError> {
    let tz: Tz = timezone
        .parse()
        .map_err(|_| ObservabilityError::InvalidTimezone {
            timezone: timezone.to_string(),
        })?;

    let offset_seconds = Utc::now()
        .with_timezone(&tz)
        .offset()
        .fix()
        .local_minus_utc();

    UtcOffset::from_whole_seconds(offset_seconds).map_err(|_| {
        ObservabilityError::InvalidTimezoneOffset {
            timezone: timezone.to_string(),
            seconds: offset_seconds,
        }
    })
}

fn make_timer(config: &LoggingConfig) -> Result<OffsetTime<Rfc3339>, ObservabilityError> {
    let offset = resolve_timezone_offset(&config.timezone)?;
    Ok(OffsetTime::new(offset, Rfc3339))
}

fn apply_timezone_for_file_rotation(config: &LoggingConfig) {
    #[cfg(unix)]
    unsafe {
        // SAFETY: called once during process startup before background workers are launched.
        std::env::set_var("TZ", &config.timezone);
    }

    #[cfg(not(unix))]
    let _ = config;
}

fn build_file_appender(config: &LoggingConfig) -> Result<RollingFileAppender, ObservabilityError> {
    let log_dir = Path::new(&config.file.dir);
    std::fs::create_dir_all(log_dir).map_err(|source| ObservabilityError::CreateLogDir {
        path: config.file.dir.clone(),
        source,
    })?;

    apply_timezone_for_file_rotation(config);

    let appender = match config.file.rotation {
        LogRotation::Never => rolling::never(log_dir, &config.file.prefix),
        LogRotation::Minutely => rolling::minutely(log_dir, &config.file.prefix),
        LogRotation::Hourly => rolling::hourly(log_dir, &config.file.prefix),
        LogRotation::Daily => rolling::daily(log_dir, &config.file.prefix),
    };

    Ok(appender)
}

fn init_stdout_subscriber(
    config: &LoggingConfig,
    env_filter: EnvFilter,
) -> Result<(), ObservabilityError> {
    let timer = make_timer(config)?;

    match config.log_format {
        LogFormat::Pretty => tracing::subscriber::set_global_default(
            tracing_subscriber::registry()
                .with(env_filter)
                .with(ErrorLayer::default())
                .with(
                    fmt::layer()
                        .pretty()
                        .with_timer(timer)
                        .with_writer(std::io::stdout),
                ),
        )?,
        LogFormat::Json => tracing::subscriber::set_global_default(
            tracing_subscriber::registry()
                .with(env_filter)
                .with(ErrorLayer::default())
                .with(
                    fmt::layer()
                        .json()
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
                        .compact()
                        .with_timer(timer)
                        .with_writer(std::io::stdout),
                ),
        )?,
    }

    Ok(())
}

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
