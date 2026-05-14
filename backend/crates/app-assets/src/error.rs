use thiserror::Error;

pub type AppAssetResult<T> = Result<T, AppAssetError>;

#[derive(Debug, Error)]
pub enum AppAssetError {
    #[error("invalid input: {0}")]
    InvalidInput(String),
    #[error("not found")]
    NotFound,
    #[error("forbidden")]
    Forbidden,
    #[error("conflict: {0}")]
    Conflict(String),
    #[error("unprocessable: {0}")]
    Unprocessable(String),
    #[error("service unavailable: {0}")]
    ServiceUnavailable(String),
    #[error("internal")]
    Internal,
}
