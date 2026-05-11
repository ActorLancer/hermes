use thiserror::Error;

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
