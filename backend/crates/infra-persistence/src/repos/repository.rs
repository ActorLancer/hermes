use app_auth::{AppAuthError, AppAuthResult, UserAuthRecord};
use domain_user::UserRole;
use rust_decimal::Decimal;
use sqlx::{PgPool, Row};

#[derive(Debug, Clone)]
pub struct WalletInitSettings {
    pub create_wallet_on_register: bool,
    pub currency: String,
    pub buyer_default_balance: Decimal,
    pub seller_default_balance: Decimal,
    pub admin_default_balance: Decimal,
}

impl Default for WalletInitSettings {
    fn default() -> Self {
        Self {
            create_wallet_on_register: true,
            currency: "CNY".to_string(),
            buyer_default_balance: Decimal::from_str_exact("100000.00")
                .expect("valid buyer default balance"),
            seller_default_balance: Decimal::from_str_exact("0.00")
                .expect("valid seller default balance"),
            admin_default_balance: Decimal::from_str_exact("0.00")
                .expect("valid admin default balance"),
        }
    }
}

#[derive(Clone)]
pub struct SqlxAuthRepositories {
    pub(crate) pool: PgPool,
    pub(crate) nats_environment: String,
    pub(crate) wallet_init: WalletInitSettings,
}

impl SqlxAuthRepositories {
    pub fn new(pool: PgPool) -> Self {
        let nats_environment =
            std::env::var("NATS_ENVIRONMENT").unwrap_or_else(|_| "dev".to_string());
        Self {
            pool,
            nats_environment,
            wallet_init: WalletInitSettings::default(),
        }
    }

    pub fn with_nats_environment(mut self, nats_environment: impl Into<String>) -> Self {
        self.nats_environment = nats_environment.into();
        self
    }

    pub fn with_wallet_init(mut self, wallet_init: WalletInitSettings) -> Self {
        self.wallet_init = wallet_init;
        self.wallet_init.currency = self.wallet_init.currency.to_ascii_uppercase();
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
