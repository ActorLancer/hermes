use axum::{Router, routing::get};
use infra_observability::http::{make_http_span, on_http_failure, on_http_response};
use tower_http::{
    // cors::{AllowHeaders, AllowMethods, AllowOrigin, ExposeHeaders},
    cors::{AllowOrigin, ExposeHeaders},
    request_id::{MakeRequestUuid, PropagateRequestIdLayer, SetRequestIdLayer},
    trace::TraceLayer,
};
use utoipa_swagger_ui::SwaggerUi;

use crate::{
    openapi::merged_openapi,
    routes::{
        assets::{
            admin_assets_router, public_assets_router, review_assets_router, seller_assets_router,
        },
        auth::{admin_auth_router, auth_router},
        authz::{admin_authz_router, me_authz_router},
        catalog::{
            admin_catalog_router, me_catalog_router, public_catalog_router, purchase_intent_router,
            seller_catalog_router,
        },
        chain::{admin_chain_router, buyer_chain_router, public_chain_router},
        health::{live, ready},
        licenses::{admin_license_router, buyer_license_router, seller_license_router},
        listings::{
            admin_listings_router, buyer_listings_router, public_listings_router,
            seller_listings_router,
        },
        notifications::notification_router,
        orders::{admin_order_payment_router, order_payment_router},
    },
    state::AppState,
};

pub fn build_router(state: AppState) -> Router {
    let api_doc = merged_openapi();

    // 工作流程：
    //
    // 收到请求
    //     ↓
    // make_http_span() 创建 Span
    //     ↓
    // 处理请求
    //     ↓
    // on_response() 或 on_failure() 记录结果
    //     ↓
    // 响应客户端
    let trace_layer = TraceLayer::new_for_http() // 创建一个 HTTP 追踪层
        .make_span_with(make_http_span) // 为每个请求创建追踪 Span，包含请求 ID、方法、URI 等信息
        .on_response(on_http_response) // 在响应时记录日志（状态码、延迟等）
        .on_failure(on_http_failure); // 在请求失败时记录错误日志

    let cors_layer = {
        let origins = state
            .config
            .http
            .cors_allowed_origins
            .iter()
            .map(|s| {
                s.parse()
                    .expect("http.cors_allowed_origins should contain valid origins")
            })
            .collect::<Vec<_>>();
        tower_http::cors::CorsLayer::new()
            .allow_origin(AllowOrigin::list(origins))
            .allow_methods([
                axum::http::Method::GET,
                axum::http::Method::POST,
                axum::http::Method::PUT,
                axum::http::Method::PATCH,
                axum::http::Method::DELETE,
                axum::http::Method::OPTIONS,
            ])
            .allow_headers([
                axum::http::header::CONTENT_TYPE,
                axum::http::header::AUTHORIZATION,
                axum::http::HeaderName::from_static("x-request-id"),
            ])
            .expose_headers(ExposeHeaders::list([axum::http::HeaderName::from_static(
                "x-request-id",
            )]))
    };

    Router::new()
        .route("/health/live", get(live))
        .route("/health/ready", get(ready))
        .nest("/api/v1/auth", auth_router(state.clone()))
        .nest("/api/v1/seller", seller_assets_router(state.clone()))
        .nest("/api/v1/seller", seller_listings_router(state.clone()))
        .nest("/api/v1/seller", seller_catalog_router(state.clone()))
        .nest("/api/v1/seller", seller_license_router(state.clone()))
        .nest("/api/v1/admin", admin_assets_router(state.clone()))
        .nest("/api/v1/admin", admin_listings_router(state.clone()))
        .nest("/api/v1/admin", admin_license_router(state.clone()))
        .nest("/api/v1/buyer", buyer_listings_router(state.clone()))
        .nest("/api/v1", buyer_license_router(state.clone()))
        .nest("/api/v1", review_assets_router(state.clone()))
        .nest("/api/v1", public_listings_router(state.clone()))
        .nest("/api/v1/public", public_catalog_router(state.clone()))
        .nest("/api/v1/public", public_assets_router(state.clone()))
        .nest("/api/v1", purchase_intent_router(state.clone()))
        .nest("/api/v1", public_chain_router(state.clone()))
        .nest("/api/v1", buyer_chain_router(state.clone()))
        .nest("/api/v1", notification_router(state.clone()))
        .nest("/api/v1", order_payment_router(state.clone()))
        .nest("/api/v1/me", me_authz_router(state.clone()))
        .nest("/api/v1/me", me_catalog_router(state.clone()))
        .nest("/api/v1/admin", admin_auth_router(state.clone()))
        .nest("/api/v1/admin", admin_authz_router(state.clone()))
        .nest("/api/v1/admin", admin_chain_router(state.clone()))
        .nest("/api/v1/admin", admin_catalog_router(state.clone()))
        .nest("/api/v1/admin", admin_order_payment_router(state.clone()))
        .merge(SwaggerUi::new("/swagger-ui").url("/openapi.json", api_doc))
        // Axum applies layers inside-out, so this order yields:
        // SetRequestId -> TraceLayer -> PropagateRequestId -> CorsLayer
        .layer(PropagateRequestIdLayer::x_request_id()) // 生成/设置请求 ID
        .layer(trace_layer) // 记录请求追踪信息
        .layer(SetRequestIdLayer::x_request_id(MakeRequestUuid)) // 将请求 ID 传播到下游服务
        .layer(cors_layer)
        .with_state(state)
}

#[cfg(test)]
mod tests {
    use app_authz::DefaultAuthorizationService;
    use app_license::LicenseService;
    use axum::{
        body::Body,
        http::{HeaderValue, Request, StatusCode},
    };
    use domain_authz::{AuthzError, ResourceContext, ResourceRef};
    use infra_auth::{
        Argon2PasswordHasher, HmacRefreshTokenGenerator, HmacVerificationCodeGenerator,
        JwtTokenIssuer, JwtTokenIssuerConfig, RedisAccessTokenBlacklist, RedisRateLimiter,
        SimpleRoleGuard,
    };
    use infra_authz_pg::PgAuthzRepository;
    use infra_authz_redis::RedisAuthzCache;
    use infra_captcha::{RedisCaptchaService, RedisLoginChallengeStore};
    use infra_config::AppConfig;
    use infra_db::{connect_database, run_migrations};
    use infra_mail::MemoryMailer;
    use infra_persistence::SqlxAuthRepositories;
    use infra_redis::connect_redis;
    use secrecy::ExposeSecret;
    use std::sync::Arc;
    use tokio::sync::OnceCell;
    use tower::ServiceExt;
    use uuid::Uuid;

    use crate::{app::effective_captcha_config, state::AppState};

    struct TestResolver;

    #[async_trait::async_trait]
    impl app_authz::ResourceResolver for TestResolver {
        async fn resolve(&self, _resource: &ResourceRef) -> Result<ResourceContext, AuthzError> {
            Err(AuthzError::ResourceNotFoundOrHidden)
        }
    }

    use super::build_router;

    static TEST_DB_MIGRATIONS: OnceCell<()> = OnceCell::const_new();

    async fn test_state() -> AppState {
        let app_config = AppConfig::load().expect("config should load");
        let db = connect_database(&app_config.database)
            .await
            .expect("db should connect");
        TEST_DB_MIGRATIONS
            .get_or_init(|| async {
                run_migrations(&db.orm)
                    .await
                    .expect("migrations should run");
            })
            .await;
        let redis = connect_redis(&app_config.redis)
            .await
            .expect("redis connection should succeed");
        let redis_state = redis.expect("redis should be enabled");
        let sqlx_pool = db.sqlx.clone().expect("sqlx should be enabled");
        let license_service = LicenseService::new(
            sqlx_pool.clone(),
            Some(redis_state.clone()),
            app_config.nats.environment.clone(),
            app_config.license.clone(),
        );
        let repos = SqlxAuthRepositories::new(sqlx_pool.clone());
        let auth_service = app_auth::AuthService {
            users: std::sync::Arc::new(repos.clone()),
            credentials: std::sync::Arc::new(repos.clone()),
            email_codes: std::sync::Arc::new(repos.clone()),
            refresh_tokens: std::sync::Arc::new(repos.clone()),
            audits: std::sync::Arc::new(repos.clone()),
            hasher: std::sync::Arc::new(Argon2PasswordHasher::new(19_456, 2, 1)),
            token_issuer: std::sync::Arc::new(JwtTokenIssuer::new(JwtTokenIssuerConfig {
                issuer: app_config.auth.issuer.clone(),
                audience: app_config.auth.audience.clone(),
                secret: app_config.auth.jwt_secret.expose_secret().to_owned(),
                access_token_ttl_seconds: app_config.auth.access_token_ttl_seconds,
            })),
            refresh_generator: std::sync::Arc::new(HmacRefreshTokenGenerator::new(
                app_config.auth.refresh_token_bytes,
                app_config.auth.hmac_secret.expose_secret().to_owned(),
            )),
            code_generator: std::sync::Arc::new(HmacVerificationCodeGenerator::new(
                app_config.auth.hmac_secret.expose_secret().to_owned(),
            )),
            mailer: std::sync::Arc::new(MemoryMailer::default()),
            captcha: std::sync::Arc::new(RedisCaptchaService::new(
                redis_state.clone(),
                effective_captcha_config(&app_config),
                app_config.auth.hmac_secret.expose_secret().to_owned(),
            )),
            rate_limiter: std::sync::Arc::new(RedisRateLimiter::new(redis_state.clone())),
            blacklist: std::sync::Arc::new(RedisAccessTokenBlacklist::new(redis_state.clone())),
            login_challenges: std::sync::Arc::new(RedisLoginChallengeStore::new(
                redis_state.clone(),
            )),
            role_guard: std::sync::Arc::new(SimpleRoleGuard),
            tx_flows: std::sync::Arc::new(repos.clone()),
            email_code_ttl_seconds: app_config.auth.email_code_ttl_seconds,
            email_code_length: app_config.auth.email_code_length as usize,
            email_code_max_attempts: app_config.auth.email_code_max_attempts,
            login_challenge_ttl_seconds: app_config.auth.login_challenge_ttl_seconds,
            access_token_ttl_seconds: app_config.auth.access_token_ttl_seconds,
            refresh_token_ttl_seconds: app_config.auth.refresh_token_ttl_seconds,
            password_min_length: app_config.auth.password_min_length,
            password_max_length: app_config.auth.password_max_length,
            login_fail_max_attempts: app_config.auth.rate_limit.login_fail_max_attempts,
            login_fail_window_seconds: app_config.auth.rate_limit.login_fail_window_seconds,
            email_code_send_interval_seconds: app_config
                .auth
                .rate_limit
                .email_code_send_interval_seconds,
            email_code_daily_limit: app_config.auth.rate_limit.email_code_daily_limit,
        };

        let authz_service = DefaultAuthorizationService {
            repo: std::sync::Arc::new(PgAuthzRepository::new(
                db.sqlx.clone().expect("sqlx should be enabled"),
                app_config.nats.environment.clone(),
            )),
            cache: Some(std::sync::Arc::new(RedisAuthzCache::new(
                redis_state.clone(),
                app_config.nats.environment.clone(),
            ))),
            resolver: std::sync::Arc::new(TestResolver),
            cache_user_roles_ttl_seconds: app_config.authz.cache_user_roles_ttl_seconds,
            cache_user_permissions_ttl_seconds: app_config.authz.cache_user_permissions_ttl_seconds,
            cache_resource_grants_ttl_seconds: app_config.authz.cache_resource_grants_ttl_seconds,
            cache_policy_version_ttl_seconds: 300,
            decision_cache_enabled: app_config.authz.decision_cache_enabled,
            decision_cache_ttl_seconds: app_config.authz.decision_cache_ttl_seconds,
            audit_deny_enabled: app_config.authz.audit_deny_enabled,
            audit_admin_action_enabled: app_config.authz.audit_admin_action_enabled,
        };

        AppState::new(
            app_config.clone(),
            db,
            Some(redis_state.clone()),
            auth_service,
            authz_service,
        )
        .with_marketplace_service(app_marketplace::MarketplaceService {
            repo: Arc::new(repos),
        })
        .with_license_service(license_service)
        .with_payment_service(app_payment::PaymentService {
            pool: sqlx_pool,
            redis: Some(redis_state),
            env: "test".to_string(),
            config: app_config.payment.clone(),
        })
    }

    async fn seed_user(state: &AppState, user_id: Uuid, username: &str, role: &str) {
        let pool = state.db.sqlx.clone().expect("sqlx enabled");
        let unique_username = format!("{username}_{user_id}");
        let unique_email = format!("{unique_username}@example.com");
        sqlx::query(
            "INSERT INTO users (id, username, email, email_normalized, display_name, role, status, email_verified_at, created_at, updated_at)
             VALUES ($1, $2, $3, $4, $5, $6, 'active', now(), now(), now())
             ON CONFLICT (id) DO NOTHING",
        )
        .bind(user_id)
        .bind(&unique_username)
        .bind(&unique_email)
        .bind(&unique_email)
        .bind(username)
        .bind(role)
        .execute(&pool)
        .await
        .expect("insert test user");
    }

    #[tokio::test]
    async fn health_live_returns_200() {
        let app = build_router(test_state().await);

        let response = app
            .oneshot(
                Request::builder()
                    .method("GET")
                    .uri("/health/live")
                    .body(Body::empty())
                    .expect("request should build"),
            )
            .await
            .expect("response should be returned");

        assert_eq!(response.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn health_ready_returns_200() {
        let app = build_router(test_state().await);

        let response = app
            .oneshot(
                Request::builder()
                    .method("GET")
                    .uri("/health/ready")
                    .body(Body::empty())
                    .expect("request should build"),
            )
            .await
            .expect("response should be returned");

        assert_eq!(response.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn health_live_response_contains_request_id_header() {
        let app = build_router(test_state().await);

        let response = app
            .oneshot(
                Request::builder()
                    .method("GET")
                    .uri("/health/live")
                    .body(Body::empty())
                    .expect("request should build"),
            )
            .await
            .expect("response should be returned");

        assert!(response.headers().get("x-request-id").is_some());
    }

    #[tokio::test]
    async fn health_live_reuses_existing_request_id() {
        let app = build_router(test_state().await);

        let request_id = HeaderValue::from_static("custom-request-id");
        let response = app
            .oneshot(
                Request::builder()
                    .method("GET")
                    .uri("/health/live")
                    .header("x-request-id", request_id.clone())
                    .body(Body::empty())
                    .expect("request should build"),
            )
            .await
            .expect("response should be returned");

        assert_eq!(response.headers().get("x-request-id"), Some(&request_id));
    }

    #[tokio::test]
    async fn auth_me_without_token_returns_401() {
        let app = build_router(test_state().await);
        let response = app
            .oneshot(
                Request::builder()
                    .method("GET")
                    .uri("/api/v1/auth/me")
                    .body(Body::empty())
                    .expect("request should build"),
            )
            .await
            .expect("response should be returned");
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn me_permissions_without_token_returns_401() {
        let app = build_router(test_state().await);
        let response = app
            .oneshot(
                Request::builder()
                    .method("GET")
                    .uri("/api/v1/me/permissions")
                    .body(Body::empty())
                    .expect("request should build"),
            )
            .await
            .expect("response should be returned");
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn me_licenses_without_token_returns_401() {
        let app = build_router(test_state().await);
        let response = app
            .oneshot(
                Request::builder()
                    .method("GET")
                    .uri("/api/v1/me/licenses")
                    .body(Body::empty())
                    .expect("request should build"),
            )
            .await
            .expect("response should be returned");
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn me_licenses_with_buyer_token_returns_200() {
        let state = test_state().await;
        let user_id = Uuid::now_v7();
        seed_user(&state, user_id, "buyer_me_licenses", "buyer").await;
        let session_id = Uuid::now_v7();
        let jti = Uuid::now_v7();
        let (token, _) = state
            .auth_service
            .token_issuer
            .issue_access_token(
                user_id,
                "buyer_me_licenses",
                "buyer",
                session_id,
                jti,
                "active",
                true,
            )
            .await
            .expect("issue token");

        let app = build_router(state);
        let response = app
            .oneshot(
                Request::builder()
                    .method("GET")
                    .uri("/api/v1/me/licenses")
                    .header("authorization", format!("Bearer {token}"))
                    .body(Body::empty())
                    .expect("request should build"),
            )
            .await
            .expect("response should be returned");
        assert_eq!(response.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn admin_licenses_with_buyer_token_returns_403() {
        let state = test_state().await;
        let user_id = Uuid::now_v7();
        seed_user(&state, user_id, "buyer_admin_licenses", "buyer").await;
        let session_id = Uuid::now_v7();
        let jti = Uuid::now_v7();
        let (token, _) = state
            .auth_service
            .token_issuer
            .issue_access_token(
                user_id,
                "buyer_admin_licenses",
                "buyer",
                session_id,
                jti,
                "active",
                true,
            )
            .await
            .expect("issue token");

        let app = build_router(state);
        let response = app
            .oneshot(
                Request::builder()
                    .method("GET")
                    .uri("/api/v1/admin/licenses")
                    .header("authorization", format!("Bearer {token}"))
                    .body(Body::empty())
                    .expect("request should build"),
            )
            .await
            .expect("response should be returned");
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
    }

    #[tokio::test]
    async fn buyer_license_invalid_uuid_returns_400() {
        let state = test_state().await;
        let user_id = Uuid::now_v7();
        seed_user(&state, user_id, "buyer_invalid_license_id", "buyer").await;
        let session_id = Uuid::now_v7();
        let jti = Uuid::now_v7();
        let (token, _) = state
            .auth_service
            .token_issuer
            .issue_access_token(
                user_id,
                "buyer_invalid_license_id",
                "buyer",
                session_id,
                jti,
                "active",
                true,
            )
            .await
            .expect("issue token");

        let app = build_router(state);
        let response = app
            .oneshot(
                Request::builder()
                    .method("GET")
                    .uri("/api/v1/licenses/not-a-uuid")
                    .header("authorization", format!("Bearer {token}"))
                    .body(Body::empty())
                    .expect("request should build"),
            )
            .await
            .expect("response should be returned");
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn auth_me_with_blacklisted_token_returns_401() {
        let state = test_state().await;
        let user_id = Uuid::now_v7();
        let session_id = Uuid::now_v7();
        let jti = Uuid::now_v7();
        let (token, _) = state
            .auth_service
            .token_issuer
            .issue_access_token(user_id, "someone", "buyer", session_id, jti, "active", true)
            .await
            .expect("issue token");
        state
            .auth_service
            .blacklist
            .add_to_blacklist(jti, 60)
            .await
            .expect("blacklist");

        let app = build_router(state);
        let response = app
            .oneshot(
                Request::builder()
                    .method("GET")
                    .uri("/api/v1/auth/me")
                    .header("authorization", format!("Bearer {token}"))
                    .body(Body::empty())
                    .expect("request should build"),
            )
            .await
            .expect("response should be returned");
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn admin_audit_non_admin_returns_403() {
        let state = test_state().await;
        let user_id = Uuid::now_v7();
        seed_user(&state, user_id, "buyer_user", "buyer").await;
        let session_id = Uuid::now_v7();
        let jti = Uuid::now_v7();
        let (token, _) = state
            .auth_service
            .token_issuer
            .issue_access_token(
                user_id,
                "buyer_user",
                "buyer",
                session_id,
                jti,
                "active",
                true,
            )
            .await
            .expect("issue token");

        let app = build_router(state);
        let response = app
            .oneshot(
                Request::builder()
                    .method("GET")
                    .uri("/api/v1/admin/auth/audit-logs")
                    .header("authorization", format!("Bearer {token}"))
                    .body(Body::empty())
                    .expect("request should build"),
            )
            .await
            .expect("response should be returned");
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
    }

    #[tokio::test]
    async fn admin_authz_roles_non_admin_returns_403() {
        let state = test_state().await;
        let user_id = Uuid::now_v7();
        seed_user(&state, user_id, "buyer_user", "buyer").await;
        let session_id = Uuid::now_v7();
        let jti = Uuid::now_v7();
        let (token, _) = state
            .auth_service
            .token_issuer
            .issue_access_token(
                user_id,
                "buyer_user",
                "buyer",
                session_id,
                jti,
                "active",
                true,
            )
            .await
            .expect("issue token");

        let app = build_router(state);
        let response = app
            .oneshot(
                Request::builder()
                    .method("GET")
                    .uri("/api/v1/admin/authz/roles")
                    .header("authorization", format!("Bearer {token}"))
                    .body(Body::empty())
                    .expect("request should build"),
            )
            .await
            .expect("response should be returned");
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
    }

    #[tokio::test]
    async fn admin_authz_roles_admin_returns_200() {
        let state = test_state().await;
        let admin_id = Uuid::now_v7();
        let sqlx_pool = state.db.sqlx.clone().expect("sqlx enabled");

        sqlx::query(
            "INSERT INTO users (id, username, email, email_normalized, display_name, role, status, email_verified_at, created_at, updated_at)
             VALUES ($1, $2, $3, $4, $5, 'admin', 'active', now(), now(), now())
             ON CONFLICT (id) DO NOTHING",
        )
        .bind(admin_id)
        .bind(format!("admin_{admin_id}"))
        .bind(format!("admin_{admin_id}@example.com"))
        .bind(format!("admin_{admin_id}@example.com"))
        .bind("admin")
        .execute(&sqlx_pool)
        .await
        .expect("insert admin user");

        let session_id = Uuid::now_v7();
        let jti = Uuid::now_v7();
        let (token, _) = state
            .auth_service
            .token_issuer
            .issue_access_token(
                admin_id,
                "admin_user",
                "admin",
                session_id,
                jti,
                "active",
                true,
            )
            .await
            .expect("issue token");

        let app = build_router(state.clone());
        let response = app
            .oneshot(
                Request::builder()
                    .method("GET")
                    .uri("/api/v1/admin/authz/roles")
                    .header("authorization", format!("Bearer {token}"))
                    .body(Body::empty())
                    .expect("request should build"),
            )
            .await
            .expect("response should be returned");
        assert_eq!(response.status(), StatusCode::OK);

        let _ = sqlx::query("DELETE FROM users WHERE id = $1")
            .bind(admin_id)
            .execute(&sqlx_pool)
            .await;
    }

    #[tokio::test]
    async fn public_auth_route_works() {
        let app = build_router(test_state().await);
        let response = app
            .oneshot(
                Request::builder()
                    .method("GET")
                    .uri("/api/v1/auth/captcha")
                    .body(Body::empty())
                    .expect("request should build"),
            )
            .await
            .expect("response should be returned");
        assert_eq!(response.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn me_permissions_with_token_returns_200() {
        let state = test_state().await;
        let user_id = Uuid::now_v7();
        seed_user(&state, user_id, "buyer_test", "buyer").await;
        let session_id = Uuid::now_v7();
        let jti = Uuid::now_v7();
        let (token, _) = state
            .auth_service
            .token_issuer
            .issue_access_token(
                user_id,
                "buyer_test",
                "buyer",
                session_id,
                jti,
                "active",
                true,
            )
            .await
            .expect("issue token");

        let app = build_router(state);
        let response = app
            .oneshot(
                Request::builder()
                    .method("GET")
                    .uri("/api/v1/me/permissions")
                    .header("authorization", format!("Bearer {token}"))
                    .body(Body::empty())
                    .expect("request should build"),
            )
            .await
            .expect("response should be returned");
        assert_eq!(response.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn legacy_me_seller_profile_route_returns_404() {
        let state = test_state().await;
        let user_id = Uuid::now_v7();
        seed_user(&state, user_id, "seller_test", "seller").await;
        let session_id = Uuid::now_v7();
        let jti = Uuid::now_v7();
        let (token, _) = state
            .auth_service
            .token_issuer
            .issue_access_token(
                user_id,
                "seller_test",
                "seller",
                session_id,
                jti,
                "active",
                true,
            )
            .await
            .expect("issue token");

        let app = build_router(state);
        let response = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/v1/me/seller-profile")
                    .header("authorization", format!("Bearer {token}"))
                    .header("content-type", "application/json")
                    .body(Body::from(
                        serde_json::to_string(&serde_json::json!({"reason": "want to sell"}))
                            .unwrap(),
                    ))
                    .expect("request should build"),
            )
            .await
            .expect("response should be returned");
        assert_eq!(response.status(), StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn mock_pay_requires_authentication() {
        let app = build_router(test_state().await);
        let response = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri(format!(
                        "/api/v1/orders/{}/payments/mock/pay",
                        Uuid::now_v7()
                    ))
                    .header("Idempotency-Key", Uuid::now_v7().to_string())
                    .body(Body::empty())
                    .expect("request should build"),
            )
            .await
            .expect("response should be returned");
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn alipay_notify_route_not_present() {
        let app = build_router(test_state().await);
        let response = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/v1/payments/alipay/notify")
                    .body(Body::empty())
                    .expect("request should build"),
            )
            .await
            .expect("response should be returned");
        assert_eq!(response.status(), StatusCode::NOT_FOUND);
    }
}
