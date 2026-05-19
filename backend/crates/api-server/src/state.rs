use std::sync::Arc;

use app_assets::AssetService;
use app_auth::AuthService;
use app_authz::DefaultAuthorizationService;
use app_license::LicenseService;
use app_marketplace::MarketplaceService;
use app_payment::PaymentService;
use infra_config::AppConfig;
use infra_db::DbState;
use infra_redis::RedisState;

#[derive(Clone)]
pub struct AppState {
    pub config: Arc<AppConfig>,
    pub db: Arc<DbState>,
    pub redis: Option<Arc<RedisState>>,
    pub auth_service: Arc<AuthService>,
    pub authz_service: Arc<DefaultAuthorizationService>,
    pub asset_service: Option<Arc<AssetService>>,
    pub marketplace_service: Option<Arc<MarketplaceService>>,
    pub payment_service: Option<Arc<PaymentService>>,
    pub license_service: Option<Arc<LicenseService>>,
}

impl AppState {
    pub fn new(
        config: AppConfig,
        db: DbState,
        redis: Option<RedisState>,
        auth_service: AuthService,
        authz_service: DefaultAuthorizationService,
    ) -> Self {
        Self {
            config: Arc::new(config),
            db: Arc::new(db),
            redis: redis.map(Arc::new),
            auth_service: Arc::new(auth_service),
            authz_service: Arc::new(authz_service),
            asset_service: None,
            marketplace_service: None,
            payment_service: None,
            license_service: None,
        }
    }

    pub fn with_asset_service(mut self, asset_service: AssetService) -> Self {
        self.asset_service = Some(Arc::new(asset_service));
        self
    }

    pub fn with_marketplace_service(mut self, marketplace_service: MarketplaceService) -> Self {
        self.marketplace_service = Some(Arc::new(marketplace_service));
        self
    }

    pub fn with_payment_service(mut self, payment_service: PaymentService) -> Self {
        self.payment_service = Some(Arc::new(payment_service));
        self
    }

    pub fn with_license_service(mut self, license_service: LicenseService) -> Self {
        self.license_service = Some(Arc::new(license_service));
        self
    }
}
