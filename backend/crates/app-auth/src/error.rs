use thiserror::Error;

pub type AppAuthResult<T> = Result<T, AppAuthError>;

#[derive(Debug, Error)]
pub enum AppAuthError {
    #[error("invalid input: {0}")]
    InvalidInput(String),
    #[error("invalid credentials")]
    InvalidCredentials,
    #[error("invalid captcha")]
    InvalidCaptcha,
    #[error("invalid email code")]
    InvalidEmailCode,
    #[error("token expired")]
    TokenExpired,
    #[error("token blacklisted")]
    TokenBlacklisted,
    #[error("permission denied")]
    PermissionDenied,
    #[error("email already registered")]
    EmailAlreadyRegistered,
    #[error("username already registered")]
    UsernameAlreadyRegistered,
    #[error("too many attempts")]
    TooManyAttempts,
    #[error("account not found")]
    AccountNotFound,
    #[error("not found")]
    NotFound,
    #[error("service unavailable: {0}")]
    ServiceUnavailable(String),
    #[error("internal error")]
    Internal,
}
