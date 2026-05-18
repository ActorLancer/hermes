use thiserror::Error;

pub type AppPaymentResult<T> = Result<T, AppPaymentError>;

#[derive(Debug, Error)]
pub enum AppPaymentError {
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
    #[error("insufficient balance")]
    InsufficientBalance,
    #[error("idempotency key required")]
    IdempotencyKeyRequired,
    #[error("idempotency conflict")]
    IdempotencyConflict,
    #[error("internal")]
    Internal,
}
