use thiserror::Error;

#[derive(Debug, Error)]
pub enum AuthzError {
    #[error("unauthorized")]
    Unauthorized,
    #[error("forbidden: {0}")]
    Forbidden(String),
    #[error("unknown permission: {0}")]
    UnknownPermission(String),
    #[error("resource not found or hidden")]
    ResourceNotFoundOrHidden,
    #[error("repository error: {0}")]
    RepositoryError(String),
    #[error("cache error: {0}")]
    CacheError(String),
}
