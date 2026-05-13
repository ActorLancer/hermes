use thiserror::Error;

#[derive(Debug, Error)]
pub enum InfraMailError {
    #[error("mail transport build failed: {0}")]
    BuildTransport(String),
    #[error("mail template render failed: {0}")]
    Render(String),
    #[error("mail send failed: {0}")]
    Send(String),
    #[error("mail health check failed: {0}")]
    Health(String),
}
