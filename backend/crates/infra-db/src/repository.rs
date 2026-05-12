//! Repository conventions for infra adapters.
//!
//! Conventions used by future repository implementations:
//! 1. Prefer receiving `impl sea_orm::ConnectionTrait` (or `&C where C: ConnectionTrait`) so
//!    the same method works with both `DatabaseConnection` and `DatabaseTransaction`.
//! 2. Repository layer must not return HTTP-specific errors.
//! 3. Repository layer must not implement business rules/invariants.
//! 4. Repository layer should map persistence errors into `InfraDbError`.
//! 5. Repository layer must not depend on `api-server`.

use sea_orm::ConnectionTrait;

/// Helper alias for repository signatures that should work on both connection and transaction.
pub trait RepositoryConnection: ConnectionTrait {}

impl<T> RepositoryConnection for T where T: ConnectionTrait {}
