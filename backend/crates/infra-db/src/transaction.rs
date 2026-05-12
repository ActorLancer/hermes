//! Transaction helpers for infrastructure repositories.
//!
//! This module intentionally keeps a thin wrapper around SeaORM transactions so
//! repositories can share the same API for `DatabaseConnection` and
//! `DatabaseTransaction` via `ConnectionTrait`.

pub use sea_orm::TransactionTrait;

use sea_orm::{DatabaseConnection, DatabaseTransaction};

use crate::error::{InfraDbError, InfraDbResult};

pub async fn begin_transaction(db: &DatabaseConnection) -> InfraDbResult<DatabaseTransaction> {
    db.begin()
        .await
        .map_err(|err| InfraDbError::Transaction(err.to_string()))
}

#[cfg(test)]
mod tests {
    use infra_config::AppConfig;

    use super::begin_transaction;
    use crate::connect_database;

    #[tokio::test]
    async fn begins_transaction_successfully() {
        let config = AppConfig::load().expect("app config should load");
        let db_state = connect_database(&config.database)
            .await
            .expect("database should connect");

        let tx = begin_transaction(&db_state.orm)
            .await
            .expect("begin should succeed");

        tx.rollback().await.expect("rollback should succeed");
    }
}
