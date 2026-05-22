use std::net::SocketAddr;
use std::sync::Arc;

use anyhow::Context;
use app_assets::AssetService;
use app_auth::Mailer;
use app_authz::DefaultAuthorizationService;
use app_license::LicenseService;
use app_marketplace::{CatalogService, MarketplaceService};
use app_payment::PaymentService;
use axum::serve;
use infra_auth::{
    Argon2PasswordHasher, HmacRefreshTokenGenerator, HmacVerificationCodeGenerator, JwtTokenIssuer,
    JwtTokenIssuerConfig, NoopAccessTokenBlacklist, RedisAccessTokenBlacklist, RedisRateLimiter,
    SimpleRoleGuard,
};
use infra_authz_pg::{DatabaseResourceResolver, PgAuthzRepository};
use infra_authz_redis::RedisAuthzCache;
use infra_captcha::{RedisCaptchaService, RedisLoginChallengeStore};
use infra_config::{AppConfig, CaptchaConfig};
use infra_db::{check_database_health, connect_database, run_migrations};
use infra_mail::MailServiceManager;
use infra_persistence::{
    BootstrapAdminInput, SqlxAuthRepositories, WalletInitSettings, seed_bootstrap_admin,
};
use infra_redis::{cleanup::cleanup_mode_name, connect_redis};
use infra_storage::S3ObjectStorage;
use rust_decimal::Decimal;
use secrecy::ExposeSecret;
use tokio::net::TcpListener;
use tokio::signal;
use tracing::info;

use crate::{router::build_router, runtime_cleanup::run_global_resource_cleanup, state::AppState};

pub(crate) fn effective_captcha_config(config: &AppConfig) -> CaptchaConfig {
    let mut captcha = config.captcha.clone();
    // Keep captcha-specific max_attempts as the primary knob, and auth rate-limit as a hard cap.
    captcha.max_attempts = captcha
        .max_attempts
        .min(config.auth.rate_limit.captcha_max_attempts);
    captcha
}

pub async fn run(config: AppConfig) -> anyhow::Result<()> {
    info!(
        frontend_base_url = %config.http.frontend_base_url,
        cors_allowed_origins = ?config.http.cors_allowed_origins,
        "http endpoint bases configured"
    );

    let db = connect_database(&config.database)
        .await
        .context("failed to connect database")?;

    if config.database.auto_migrate {
        run_migrations(&db.orm)
            .await
            .context("failed to run database migrations")?;
    }

    let redis = connect_redis(&config.redis)
        .await
        .context("failed to initialize redis")?;
    let redis = redis.context("auth core requires redis, but redis is disabled")?;
    info!(
        key_prefix = %redis.key_prefix,
        cleanup_mode = %cleanup_mode_name(&redis.cleanup_patterns),
        cleanup_patterns = ?redis.cleanup_patterns,
        "redis shutdown cleanup strategy configured"
    );

    let sqlx_pool = db
        .sqlx
        .clone()
        .context("auth core requires sqlx pool; set database.enable_sqlx_pool=true")?;
    seed_bootstrap_admin(
        &sqlx_pool,
        BootstrapAdminInput {
            username: &config.auth.bootstrap_admin_username,
            email: &config.auth.bootstrap_admin_email,
            display_name: &config.auth.bootstrap_admin_display_name,
            password: config.auth.bootstrap_admin_password.expose_secret(),
            argon2_memory_cost_kib: config.auth.password_argon2_memory_cost_kib,
            argon2_time_cost: config.auth.password_argon2_time_cost,
            argon2_parallelism: config.auth.password_argon2_parallelism,
        },
    )
    .await
    .context("failed to seed bootstrap admin")?;

    let repos = SqlxAuthRepositories::new(sqlx_pool.clone()).with_wallet_init(WalletInitSettings {
        create_wallet_on_register: config.payment.mock.create_wallet_on_register,
        currency: config.payment.currency.to_ascii_uppercase(),
        buyer_default_balance: Decimal::from_str_exact(&config.payment.mock.buyer_default_balance)
            .context("invalid payment.mock.buyer_default_balance")?,
        seller_default_balance: Decimal::from_str_exact(
            &config.payment.mock.seller_default_balance,
        )
        .context("invalid payment.mock.seller_default_balance")?,
        admin_default_balance: Decimal::from_str_exact(&config.payment.mock.admin_default_balance)
            .context("invalid payment.mock.admin_default_balance")?,
    });

    let password_hasher = Argon2PasswordHasher::new(
        config.auth.password_argon2_memory_cost_kib,
        config.auth.password_argon2_time_cost,
        config.auth.password_argon2_parallelism,
    );
    let token_issuer = JwtTokenIssuer::new(JwtTokenIssuerConfig {
        issuer: config.auth.issuer.clone(),
        audience: config.auth.audience.clone(),
        secret: config.auth.jwt_secret.expose_secret().to_owned(),
        access_token_ttl_seconds: config.auth.access_token_ttl_seconds,
    });
    let refresh_gen = HmacRefreshTokenGenerator::new(
        config.auth.refresh_token_bytes,
        config.auth.hmac_secret.expose_secret().to_owned(),
    );
    let code_gen =
        HmacVerificationCodeGenerator::new(config.auth.hmac_secret.expose_secret().to_owned());
    let mailer = MailServiceManager::new(config.mail.clone())
        .context("failed to build mail service manager")?;
    mailer
        .health_check()
        .await
        .context("mail is mandatory; health check failed")?;

    let captcha_service = RedisCaptchaService::new(
        redis.clone(),
        effective_captcha_config(&config),
        config.auth.hmac_secret.expose_secret().to_owned(),
    );
    info!(
        captcha_enabled = config.captcha.enabled,
        captcha_length = config.captcha.length,
        captcha_complexity = config.captcha.complexity,
        captcha_ttl_seconds = config.captcha.ttl_seconds,
        "captcha effective config loaded"
    );
    let rate_limiter = RedisRateLimiter::new(redis.clone());
    let blacklist: std::sync::Arc<dyn app_auth::AccessTokenBlacklist> =
        if config.auth.access_token_blacklist_enabled {
            std::sync::Arc::new(RedisAccessTokenBlacklist::new(redis.clone()))
        } else {
            std::sync::Arc::new(NoopAccessTokenBlacklist)
        };
    let challenge_store = RedisLoginChallengeStore::new(redis.clone());
    let role_guard = SimpleRoleGuard;

    let auth_service = app_auth::AuthService {
        users: std::sync::Arc::new(repos.clone()),
        credentials: std::sync::Arc::new(repos.clone()),
        email_codes: std::sync::Arc::new(repos.clone()),
        refresh_tokens: std::sync::Arc::new(repos.clone()),
        audits: std::sync::Arc::new(repos.clone()),
        hasher: std::sync::Arc::new(password_hasher),
        token_issuer: std::sync::Arc::new(token_issuer),
        refresh_generator: std::sync::Arc::new(refresh_gen),
        code_generator: std::sync::Arc::new(code_gen),
        mailer: std::sync::Arc::new(mailer),
        captcha: std::sync::Arc::new(captcha_service),
        rate_limiter: std::sync::Arc::new(rate_limiter),
        blacklist,
        login_challenges: std::sync::Arc::new(challenge_store),
        role_guard: std::sync::Arc::new(role_guard),
        tx_flows: std::sync::Arc::new(repos.clone()),
        email_code_ttl_seconds: config.auth.email_code_ttl_seconds,
        email_code_length: config.auth.email_code_length as usize,
        email_code_max_attempts: config.auth.email_code_max_attempts,
        login_challenge_ttl_seconds: config.auth.login_challenge_ttl_seconds,
        access_token_ttl_seconds: config.auth.access_token_ttl_seconds,
        refresh_token_ttl_seconds: config.auth.refresh_token_ttl_seconds,
        password_min_length: config.auth.password_min_length,
        password_max_length: config.auth.password_max_length,
        login_fail_max_attempts: config.auth.rate_limit.login_fail_max_attempts,
        login_fail_window_seconds: config.auth.rate_limit.login_fail_window_seconds,
        email_code_send_interval_seconds: config.auth.rate_limit.email_code_send_interval_seconds,
        email_code_daily_limit: config.auth.rate_limit.email_code_daily_limit,
    };

    let db_health = check_database_health(&db).await;
    info!(status = ?db_health.status, "database warmup health check completed");

    let authz_repo = PgAuthzRepository::new(sqlx_pool.clone(), config.nats.environment.clone());
    let authz_cache = if config.authz.cache_enabled {
        Some(std::sync::Arc::new(RedisAuthzCache::new(
            redis.clone(),
            config.nats.environment.clone(),
        )) as std::sync::Arc<dyn app_authz::AuthzCache>)
    } else {
        None
    };
    let authz_service = DefaultAuthorizationService {
        repo: std::sync::Arc::new(authz_repo),
        cache: authz_cache,
        resolver: std::sync::Arc::new(DatabaseResourceResolver::new(sqlx_pool.clone())),
        cache_user_roles_ttl_seconds: config.authz.cache_user_roles_ttl_seconds,
        cache_user_permissions_ttl_seconds: config.authz.cache_user_permissions_ttl_seconds,
        cache_resource_grants_ttl_seconds: config.authz.cache_resource_grants_ttl_seconds,
        cache_policy_version_ttl_seconds: 300,
        decision_cache_enabled: config.authz.decision_cache_enabled,
        decision_cache_ttl_seconds: config.authz.decision_cache_ttl_seconds,
        audit_deny_enabled: config.authz.audit_deny_enabled,
        audit_admin_action_enabled: config.authz.audit_admin_action_enabled,
    };

    let storage = S3ObjectStorage::from_config(&config)
        .await
        .context("failed to initialize storage adapter")?;
    let asset_service = AssetService {
        repo: Arc::new(repos.clone()),
        storage: Arc::new(storage),
        publisher: Arc::new(repos.clone()),
        raw_bucket: config.lakehouse.raw_bucket.clone(),
        staging_bucket: config.lakehouse.staging_bucket.clone(),
        pii_mode: config.pii.mode.clone(),
    };
    let marketplace_service = MarketplaceService {
        repo: Arc::new(repos.clone()),
    };
    let catalog_service = CatalogService::new(
        sqlx_pool.clone(),
        Some(Arc::new(redis.clone())),
        config.catalog.clone(),
        config.nats.environment.clone(),
    );
    let payment_service = PaymentService {
        pool: sqlx_pool.clone(),
        redis: Some(redis.clone()),
        env: config.nats.environment.clone(),
        config: config.payment.clone(),
    };
    let license_service = LicenseService::new(
        sqlx_pool.clone(),
        Some(redis.clone()),
        config.nats.environment.clone(),
        config.license.clone(),
    );

    let state = AppState::new(config.clone(), db, Some(redis), auth_service, authz_service)
        .with_asset_service(asset_service)
        .with_marketplace_service(marketplace_service)
        .with_catalog_service(catalog_service)
        .with_payment_service(payment_service)
        .with_license_service(license_service);

    let app = build_router(state.clone());
    let addr: SocketAddr = config
        .bind_addr()
        .parse()
        .context("failed to parse bind address")?;

    let listener = TcpListener::bind(addr)
        .await
        .context("failed to bind tcp listener")?;
    info!(address = %addr, "api-server listening");

    serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(shutdown_signal(state))
    .await
    .context("axum server exited unexpectedly")?;

    Ok(())
}

async fn shutdown_signal(state: AppState) {
    let ctrl_c = async {
        signal::ctrl_c()
            .await
            .expect("failed to install Ctrl+C handler");
    };

    #[cfg(unix)]
    let terminate = async {
        signal::unix::signal(signal::unix::SignalKind::terminate())
            .expect("failed to install SIGTERM handler")
            .recv()
            .await;
    };

    // Non-Unix fallback keeps graceful shutdown behavior via Ctrl+C.
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => {},
        _ = terminate => {},
    }

    info!("shutdown signal received");
    run_global_resource_cleanup(&state).await;
}
