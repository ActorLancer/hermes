use thiserror::Error;

pub type AppLicenseResult<T> = Result<T, AppLicenseError>;

#[derive(Debug, Error)]
pub enum AppLicenseError {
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
    #[error("unauthorized")]
    Unauthorized,
    #[error("internal")]
    Internal,
}
