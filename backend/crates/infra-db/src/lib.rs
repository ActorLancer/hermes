pub mod config;
pub mod connection;
pub mod error;
pub mod health;
pub mod migration;
pub mod pagination;
pub mod repository;
pub mod transaction;

pub use config::DatabaseConfig;
pub use connection::{DbState, connect_database, connect_database_with_schema};
pub use error::{InfraDbError, InfraDbResult};
pub use health::{CheckState, HealthCheckResult, check_database_health};
pub use migration::run_migrations;
pub use pagination::{PageRequest, PageResult};
pub use transaction::begin_transaction;
