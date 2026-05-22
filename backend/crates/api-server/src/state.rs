use std::sync::Arc;

use app_assets::AssetService;
use app_auth::AuthService;
use app_authz::DefaultAuthorizationService;
use app_license::LicenseService;
use app_marketplace::{CatalogService, MarketplaceService};
use app_payment::PaymentService;
use infra_config::AppConfig;
use infra_db::DbState;
use infra_redis::RedisState;
use ipnet::IpNet;

#[derive(Clone)]
pub struct AppState {
    pub config: Arc<AppConfig>,
    pub db: Arc<DbState>,
    pub redis: Option<Arc<RedisState>>,
    pub auth_service: Arc<AuthService>,
    pub authz_service: Arc<DefaultAuthorizationService>,
    pub asset_service: Option<Arc<AssetService>>,
    pub marketplace_service: Option<Arc<MarketplaceService>>,
    pub catalog_service: Option<Arc<CatalogService>>,
    pub payment_service: Option<Arc<PaymentService>>,
    pub license_service: Option<Arc<LicenseService>>,
    pub trusted_proxy_cidrs: Arc<Vec<IpNet>>,
}

impl AppState {
    pub fn new(
        config: AppConfig,
        db: DbState,
        redis: Option<RedisState>,
        auth_service: AuthService,
        authz_service: DefaultAuthorizationService,
    ) -> Self {
        let trusted_proxy_cidrs = config
            .http
            .trusted_proxy_cidrs
            .iter()
            .filter_map(|cidr| cidr.parse::<IpNet>().ok())
            .collect::<Vec<_>>();
        Self {
            config: Arc::new(config),
            db: Arc::new(db),
            redis: redis.map(Arc::new),
            auth_service: Arc::new(auth_service),
            authz_service: Arc::new(authz_service),
            asset_service: None,
            marketplace_service: None,
            catalog_service: None,
            payment_service: None,
            license_service: None,
            trusted_proxy_cidrs: Arc::new(trusted_proxy_cidrs),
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

    pub fn with_catalog_service(mut self, catalog_service: CatalogService) -> Self {
        self.catalog_service = Some(Arc::new(catalog_service));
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
