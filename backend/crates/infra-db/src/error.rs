use sea_orm::{DbErr, RuntimeErr};
use thiserror::Error;

pub type InfraDbResult<T> = Result<T, InfraDbError>;

#[derive(Debug, Error, PartialEq, Eq)]
pub enum InfraDbError {
    #[error("database connection error: {0}")]
    Connection(String),

    #[error("database transaction error: {0}")]
    Transaction(String),

    #[error("database query error: {0}")]
    Query(String),

    #[error("database unique constraint violation: {constraint:?}")]
    UniqueViolation { constraint: Option<String> },

    #[error("database foreign key violation: {constraint:?}")]
    ForeignKeyViolation { constraint: Option<String> },

    #[error("database not-null violation: {column:?}")]
    NotNullViolation { column: Option<String> },

    #[error("resource not found: {resource}")]
    NotFound { resource: &'static str },

    #[error("database migration error: {0}")]
    Migration(String),

    #[error("database unknown error: {0}")]
    Unknown(String),
}

impl From<DbErr> for InfraDbError {
    fn from(value: DbErr) -> Self {
        map_db_err(value)
    }
}

impl From<sqlx::Error> for InfraDbError {
    fn from(value: sqlx::Error) -> Self {
        InfraDbError::Query(value.to_string())
    }
}

fn map_db_err(err: DbErr) -> InfraDbError {
    match err {
        DbErr::RecordNotFound(_) | DbErr::RecordNotUpdated => {
            InfraDbError::NotFound { resource: "record" }
        }
        DbErr::Migration(message) => InfraDbError::Migration(message),
        DbErr::ConnectionAcquire(acquire_err) => InfraDbError::Connection(acquire_err.to_string()),
        DbErr::Conn(runtime) => InfraDbError::Connection(runtime.to_string()),
        DbErr::Exec(runtime) | DbErr::Query(runtime) => map_runtime_err(runtime),
        DbErr::Custom(message)
        | DbErr::Type(message)
        | DbErr::Json(message)
        | DbErr::AttrNotSet(message) => map_message_or_unknown(message),
        other => InfraDbError::Unknown(other.to_string()),
    }
}

fn map_runtime_err(runtime: RuntimeErr) -> InfraDbError {
    let raw = runtime.to_string();

    if let RuntimeErr::SqlxError(sqlx::Error::Database(db_err)) = &runtime {
        if let Some(pg_err) = db_err.try_downcast_ref::<sqlx::postgres::PgDatabaseError>() {
            let code = pg_err.code();
            let constraint = pg_err.constraint().map(ToOwned::to_owned);
            let column = pg_err.column().map(ToOwned::to_owned);

            return if code == "23505" {
                InfraDbError::UniqueViolation { constraint }
            } else if code == "23503" {
                InfraDbError::ForeignKeyViolation { constraint }
            } else if code == "23502" {
                InfraDbError::NotNullViolation { column }
            } else {
                map_message_or_unknown(raw)
            };
        }
    }

    map_message_or_unknown(raw)
}

fn map_message_or_unknown(message: String) -> InfraDbError {
    if let Some(mapped) = map_postgres_text_error(&message) {
        return mapped;
    }

    InfraDbError::Unknown(message)
}

fn map_postgres_text_error(message: &str) -> Option<InfraDbError> {
    if message.contains("SQLSTATE 23505") || message.contains("duplicate key value") {
        return Some(InfraDbError::UniqueViolation {
            constraint: extract_quoted_value(message, "constraint \"")
                .or_else(|| extract_quoted_value(message, "index \"")),
        });
    }

    if message.contains("SQLSTATE 23503") || message.contains("foreign key constraint") {
        return Some(InfraDbError::ForeignKeyViolation {
            constraint: extract_quoted_value(message, "constraint \""),
        });
    }

    if message.contains("SQLSTATE 23502") || message.contains("violates not-null constraint") {
        return Some(InfraDbError::NotNullViolation {
            column: extract_quoted_value(message, "column \""),
        });
    }

    None
}

fn extract_quoted_value(message: &str, prefix: &str) -> Option<String> {
    let (_, tail) = message.split_once(prefix)?;
    let (value, _) = tail.split_once('"')?;
    Some(value.to_string())
}

#[cfg(test)]
mod tests {
    use sea_orm::{DbErr, RuntimeErr};

    use super::{InfraDbError, map_postgres_text_error};

    #[test]
    fn maps_record_not_found_to_not_found() {
        let err = InfraDbError::from(DbErr::RecordNotFound("missing".to_string()));
        assert_eq!(err, InfraDbError::NotFound { resource: "record" });
    }

    #[test]
    fn maps_record_not_updated_to_not_found() {
        let err = InfraDbError::from(DbErr::RecordNotUpdated);
        assert_eq!(err, InfraDbError::NotFound { resource: "record" });
    }

    #[test]
    fn maps_runtime_sqlstate_23505_text() {
        let msg =
            "duplicate key value violates unique constraint \"users_email_key\" (SQLSTATE 23505)";
        let mapped = map_postgres_text_error(msg).expect("error should map");
        assert_eq!(
            mapped,
            InfraDbError::UniqueViolation {
                constraint: Some("users_email_key".to_string())
            }
        );
    }

    #[test]
    fn maps_runtime_sqlstate_23503_text() {
        let msg = "insert or update on table \"orders\" violates foreign key constraint \"orders_user_id_fkey\" (SQLSTATE 23503)";
        let mapped = map_postgres_text_error(msg).expect("error should map");
        assert_eq!(
            mapped,
            InfraDbError::ForeignKeyViolation {
                constraint: Some("orders_user_id_fkey".to_string())
            }
        );
    }

    #[test]
    fn maps_runtime_sqlstate_23502_text() {
        let msg = "null value in column \"email\" violates not-null constraint (SQLSTATE 23502)";
        let mapped = map_postgres_text_error(msg).expect("error should map");
        assert_eq!(
            mapped,
            InfraDbError::NotNullViolation {
                column: Some("email".to_string())
            }
        );
    }

    #[test]
    fn maps_conn_runtime_error_to_connection() {
        let db_err = DbErr::Conn(RuntimeErr::Internal("connection lost".to_string()));
        let mapped = InfraDbError::from(db_err);
        assert_eq!(
            mapped,
            InfraDbError::Connection("connection lost".to_string())
        );
    }

    #[test]
    fn maps_unknown_custom_to_unknown() {
        let mapped = InfraDbError::from(DbErr::Custom("some custom issue".to_string()));
        assert_eq!(
            mapped,
            InfraDbError::Unknown("some custom issue".to_string())
        );
    }

    #[test]
    fn display_contains_constraint_name() {
        let err = InfraDbError::UniqueViolation {
            constraint: Some("users_email_key".to_string()),
        };
        let rendered = err.to_string();
        assert!(rendered.contains("users_email_key"));
    }

    #[test]
    fn display_contains_column_name() {
        let err = InfraDbError::NotNullViolation {
            column: Some("email".to_string()),
        };
        let rendered = err.to_string();
        assert!(rendered.contains("email"));
    }
}
