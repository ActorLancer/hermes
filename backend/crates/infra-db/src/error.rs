use thiserror::Error;

#[derive(Debug, Error)]
pub enum InfraDbError {
    #[error("database config error: {0}")]
    Config(String),

    #[error("database connection error: {0}")]
    Connect(String),

    #[error("database migration error: {0}")]
    Migration(String),

    #[error("database query error: {0}")]
    Query(String),

    #[error("database transaction error: {0}")]
    Transaction(String), // 事务

    #[error("database pool error: {0}")]
    Pool(String),
}

impl From<sea_orm::DbErr> for InfraDbError {
    fn from(value: sea_orm::DbErr) -> Self {
        Self::Query(value.to_string())
    }
}

impl From<sqlx::Error> for InfraDbError {
    fn from(value: sqlx::Error) -> Self {
        Self::Query(value.to_string())
    }
}
