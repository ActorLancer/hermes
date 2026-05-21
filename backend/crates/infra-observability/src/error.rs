use thiserror::Error;

use crate::redact::redact_field;

#[derive(Debug, Error)]
pub enum ObservabilityError {
    #[error("failed to initialize tracing subscriber: {0}")]
    Init(#[from] tracing::subscriber::SetGlobalDefaultError),

    #[error("failed to create log directory `{path}`: {source}")]
    CreateLogDir {
        path: String,
        #[source]
        source: std::io::Error,
    },

    #[error("failed to create/open log file in `{path}`: {source}")]
    CreateLogFile {
        path: String,
        #[source]
        source: std::io::Error,
    },

    #[error("log file appender panicked while initializing in `{path}`: {reason}")]
    CreateLogFilePanic { path: String, reason: String },

    #[error("invalid timezone `{timezone}`; expected an IANA timezone like `Asia/Shanghai`")]
    InvalidTimezone { timezone: String },

    #[error("timezone `{timezone}` produced an invalid UTC offset in seconds: {seconds}")]
    InvalidTimezoneOffset { timezone: String, seconds: i32 },
}

pub fn log_error<E: std::fmt::Display>(error: E, operation: &'static str) {
    tracing::error!(
        error = %error,
        operation,
        "operation failed"
    );
}

pub fn log_error_with_fields<E: std::fmt::Display>(
    error: E,
    operation: &'static str,
    fields: &[(&str, &str)],
) {
    let fields = fields
        .iter()
        .map(|(k, v)| format!("{k}={}", redact_field(k, v)))
        .collect::<Vec<_>>()
        .join(", ");

    tracing::error!(
        error = %error,
        operation,
        fields = %fields,
        "operation failed"
    );
}
