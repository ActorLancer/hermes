use app_auth::{AppAuthError, AppAuthResult, UserAuthRecord};
use domain_user::UserRole;
use sqlx::{PgPool, Row};

#[derive(Clone)]
pub struct SqlxAuthRepositories {
    pub(crate) pool: PgPool,
    pub(crate) nats_environment: String,
}

impl SqlxAuthRepositories {
    pub fn new(pool: PgPool) -> Self {
        let nats_environment =
            std::env::var("NATS_ENVIRONMENT").unwrap_or_else(|_| "dev".to_string());
        Self {
            pool,
            nats_environment,
        }
    }

    pub fn with_nats_environment(mut self, nats_environment: impl Into<String>) -> Self {
        self.nats_environment = nats_environment.into();
        self
    }

    pub(crate) fn role_from_str(value: &str) -> AppAuthResult<UserRole> {
        value.parse().map_err(|_| AppAuthError::Internal)
    }

    pub(crate) fn to_user(row: &sqlx::postgres::PgRow) -> AppAuthResult<UserAuthRecord> {
        Ok(UserAuthRecord {
            id: row.try_get("id").map_err(|_| AppAuthError::Internal)?,
            username: row
                .try_get("username")
                .map_err(|_| AppAuthError::Internal)?,
            email: row.try_get("email").map_err(|_| AppAuthError::Internal)?,
            email_normalized: row
                .try_get("email_normalized")
                .map_err(|_| AppAuthError::Internal)?,
            display_name: row
                .try_get("display_name")
                .map_err(|_| AppAuthError::Internal)?,
            role: Self::role_from_str(
                &row.try_get::<String, _>("role")
                    .map_err(|_| AppAuthError::Internal)?,
            )?,
            status: row.try_get("status").map_err(|_| AppAuthError::Internal)?,
            email_verified_at: row.try_get("email_verified_at").ok(),
        })
    }
}
