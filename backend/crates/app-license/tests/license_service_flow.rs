use app_license::{AppLicenseError, LicenseService, OrderPaidEvent};
use hmac::{Hmac, Mac};
use infra_chain_postgres::{ChainPostgresRepository, CreateLicenseProofInput};
use infra_config::AppConfig;
use infra_db::{connect_database, run_migrations};
use infra_redis::{RedisState, connect_redis};
use secrecy::ExposeSecret;
use serde::Serialize;
use serial_test::serial;
use sha2::Sha256;
use sqlx::{Error as SqlxError, PgPool, Row};
use time::OffsetDateTime;
use tokio::sync::OnceCell;
use uuid::Uuid;

static TEST_DB_MIGRATIONS: OnceCell<()> = OnceCell::const_new();
type HmacSha256 = Hmac<Sha256>;

fn assert_constraint_violation(err: SqlxError, constraint_name: &str) {
    match err {
        SqlxError::Database(db_err) => {
            let actual = db_err.constraint();
            assert_eq!(
                actual,
                Some(constraint_name),
                "expected constraint {constraint_name}, got {:?}, message={}",
                actual,
                db_err.message()
            );
        }
        other => panic!("expected database constraint violation, got {other:?}"),
    }
}

async fn setup() -> (PgPool, LicenseService, AppConfig) {
    let cfg = AppConfig::load().expect("config load");
    let db = connect_database(&cfg.database).await.expect("db connect");
    TEST_DB_MIGRATIONS
        .get_or_init(|| async {
            run_migrations(&db.orm).await.expect("run migrations");
        })
        .await;

    let pool = db.sqlx.expect("sqlx pool");
    let service = LicenseService::new(
        pool.clone(),
        None,
        cfg.nats.environment.clone(),
        cfg.license.clone(),
    );
    (pool, service, cfg)
}

async fn setup_with_redis() -> (PgPool, LicenseService, AppConfig, RedisState) {
    let cfg = AppConfig::load().expect("config load");
    let db = connect_database(&cfg.database).await.expect("db connect");
    TEST_DB_MIGRATIONS
        .get_or_init(|| async {
            run_migrations(&db.orm).await.expect("run migrations");
        })
        .await;

    let pool = db.sqlx.expect("sqlx pool");
    let redis = connect_redis(&cfg.redis)
        .await
        .expect("connect redis")
        .expect("redis enabled");
    let service = LicenseService::new(
        pool.clone(),
        Some(redis.clone()),
        cfg.nats.environment.clone(),
        cfg.license.clone(),
    );
    (pool, service, cfg, redis)
}

async fn create_user(pool: &PgPool, role: &str, label: &str) -> Uuid {
    let id = Uuid::now_v7();
    let username = format!("{label}_{}", id.as_simple());
    let email = format!("{username}@example.com");
    sqlx::query(
        r#"
        INSERT INTO users (
            id, username, email, email_normalized, display_name,
            role, status, email_verified_at, created_at, updated_at
        ) VALUES ($1,$2,$3,$4,$5,$6,'active',NOW(),NOW(),NOW())
        "#,
    )
    .bind(id)
    .bind(&username)
    .bind(&email)
    .bind(&email)
    .bind(label)
    .bind(role)
    .execute(pool)
    .await
    .expect("insert user");
    id
}

fn issue_advisory_lock_key(order_id: Uuid) -> i64 {
    let mut key_bytes = [0_u8; 8];
    key_bytes.copy_from_slice(&order_id.as_bytes()[..8]);
    i64::from_be_bytes(key_bytes)
}

fn hash_api_key(pepper: &str, raw_key: &str) -> String {
    let mut mac = <HmacSha256 as Mac>::new_from_slice(pepper.as_bytes()).expect("valid pepper");
    mac.update(raw_key.as_bytes());
    hex::encode(mac.finalize().into_bytes())
}

struct SeededOrder {
    order_id: Uuid,
    order_item_id: Uuid,
    buyer_id: Uuid,
    seller_id: Uuid,
}

async fn seed_order(
    pool: &PgPool,
    status: &str,
    delivery_mode: &str,
    valid_days: Option<i32>,
    download_limit: Option<i32>,
    api_call_limit: Option<i64>,
) -> SeededOrder {
    let buyer_id = create_user(pool, "buyer", "license_buyer").await;
    let seller_id = create_user(pool, "seller", "license_seller").await;

    let asset_id = Uuid::now_v7();
    let version_id = Uuid::now_v7();
    let listing_id = Uuid::now_v7();
    let sales_plan_id = Uuid::now_v7();
    let sales_plan_version_id = Uuid::now_v7();
    let order_id = Uuid::now_v7();
    let order_item_id = Uuid::now_v7();

    sqlx::query(
        r#"
        INSERT INTO data_assets (
            id, owner_user_id, title, slug, visibility, status, created_at, updated_at
        ) VALUES ($1,$2,'asset',$3,'public','approved',NOW(),NOW())
        "#,
    )
    .bind(asset_id)
    .bind(seller_id)
    .bind(format!("asset-{}", Uuid::now_v7().as_simple()))
    .execute(pool)
    .await
    .expect("insert asset");

    sqlx::query(
        r#"
        INSERT INTO data_asset_versions (
            id, asset_id, version_no, status, created_by, created_at, updated_at
        ) VALUES ($1,$2,1,'approved',$3,NOW(),NOW())
        "#,
    )
    .bind(version_id)
    .bind(asset_id)
    .bind(seller_id)
    .execute(pool)
    .await
    .expect("insert version");

    sqlx::query("UPDATE data_assets SET current_version_id=$2 WHERE id=$1")
        .bind(asset_id)
        .bind(version_id)
        .execute(pool)
        .await
        .expect("update current version");

    if matches!(delivery_mode, "download" | "download_and_api") {
        sqlx::query(
            r#"
            INSERT INTO data_asset_files (
                id, asset_id, version_id, owner_user_id, original_filename, safe_filename,
                file_ext, declared_mime, detected_mime, detected_format, file_role,
                size_bytes, sha256, blake3, minio_bucket, minio_object_key, minio_etag,
                upload_status, ingestion_status, created_at, uploaded_at, completed_at
            ) VALUES (
                $1,$2,$3,$4,'dataset.parquet','dataset.parquet',
                'parquet','application/octet-stream','application/octet-stream','parquet','source',
                128,'sha256-demo','blake3-demo','hermes-raw',$5,'etag-demo',
                'completed','not_started',NOW(),NOW(),NOW()
            )
            "#,
        )
        .bind(Uuid::now_v7())
        .bind(asset_id)
        .bind(version_id)
        .bind(seller_id)
        .bind(format!(
            "assets/{asset_id}/versions/{version_id}/dataset.parquet"
        ))
        .execute(pool)
        .await
        .expect("insert completed file");
    }

    sqlx::query(
        r#"
        INSERT INTO listings (
            id, seller_id, asset_id, asset_version_id, title, slug, summary,
            visibility, status, content_hash, created_by, created_at, updated_at
        ) VALUES (
            $1,$2,$3,$4,'listing',$5,'summary',
            'public'::listing_visibility,'active'::listing_status,$6,$2,NOW(),NOW()
        )
        "#,
    )
    .bind(listing_id)
    .bind(seller_id)
    .bind(asset_id)
    .bind(version_id)
    .bind(format!("listing-{}", Uuid::now_v7().as_simple()))
    .bind(format!("content-{}", Uuid::now_v7().as_simple()))
    .execute(pool)
    .await
    .expect("insert listing");

    sqlx::query(
        r#"
        INSERT INTO sales_plans (
            id, listing_id, seller_id, asset_id, asset_version_id,
            name, status, billing_model, license_scope, delivery_mode,
            currency, price_amount, valid_days, download_limit, api_call_limit,
            api_rate_limit_per_minute, min_purchase_quantity, created_by, created_at, updated_at
        ) VALUES (
            $1,$2,$3,$4,$5,
            'plan','active'::sales_plan_status,'one_time'::billing_model,'download_once'::license_scope,$6::delivery_mode,
            'CNY',100.000000,$7,$8,$9,
            60,1,$3,NOW(),NOW()
        )
        "#,
    )
    .bind(sales_plan_id)
    .bind(listing_id)
    .bind(seller_id)
    .bind(asset_id)
    .bind(version_id)
    .bind(delivery_mode)
    .bind(valid_days)
    .bind(download_limit)
    .bind(api_call_limit)
    .execute(pool)
    .await
    .expect("insert sales plan");

    sqlx::query(
        r#"
        INSERT INTO sales_plan_versions (
            id, sales_plan_id, version_no, listing_id, asset_id, asset_version_id,
            name, billing_model, license_scope, delivery_mode,
            currency, price_amount, valid_days, download_limit, api_call_limit,
            api_rate_limit_per_minute, terms, snapshot_hash, created_by, created_at
        ) VALUES (
            $1,$2,1,$3,$4,$5,
            'plan-v1','one_time'::billing_model,'download_once'::license_scope,$6::delivery_mode,
            'CNY',100.000000,$7,$8,$9,
            60,'{}'::jsonb,$10,$11,NOW()
        )
        "#,
    )
    .bind(sales_plan_version_id)
    .bind(sales_plan_id)
    .bind(listing_id)
    .bind(asset_id)
    .bind(version_id)
    .bind(delivery_mode)
    .bind(valid_days)
    .bind(download_limit)
    .bind(api_call_limit)
    .bind(format!("snapshot-{}", Uuid::now_v7().as_simple()))
    .bind(seller_id)
    .execute(pool)
    .await
    .expect("insert sales plan version");

    if matches!(delivery_mode, "api" | "download_and_api") {
        let provider_connection_id = Uuid::now_v7();
        sqlx::query(
            r#"
            INSERT INTO api_provider_connections (
                id, seller_id, asset_id, name, provider_mode, base_url, auth_type, encrypted_credentials,
                status, health_status, created_at, updated_at
            ) VALUES (
                $1,$2,$3,'test-hosted','hosted',NULL,'none',NULL,
                'active','healthy',NOW(),NOW()
            )
            "#,
        )
        .bind(provider_connection_id)
        .bind(seller_id)
        .bind(asset_id)
        .execute(pool)
        .await
        .expect("insert api provider connection");

        let endpoint_id = Uuid::now_v7();
        sqlx::query(
            r#"
            INSERT INTO api_endpoint_specs (
                id, provider_connection_id, asset_id, seller_id, endpoint_key, title, description,
                provider_mode, public_path, method, status, created_at, updated_at
            ) VALUES (
                $1,$2,$3,$4,'test_hosted','test hosted','test hosted endpoint',
                'hosted','/test/hosted','POST','active',NOW(),NOW()
            )
            "#,
        )
        .bind(endpoint_id)
        .bind(provider_connection_id)
        .bind(asset_id)
        .bind(seller_id)
        .execute(pool)
        .await
        .expect("insert api endpoint spec");

        sqlx::query(
            r#"
            INSERT INTO api_hosted_query_templates (
                id, endpoint_id, template_version, clickhouse_database, clickhouse_view,
                sql_template, parameter_schema, response_schema, allowed_columns, required_filters,
                max_rows, max_response_bytes, max_execution_time_ms,
                status, created_by, reviewed_by, reviewed_at, created_at, updated_at
            ) VALUES (
                $1,$2,1,'default','test_hosted_view',
                'SELECT 1 FORMAT JSON','{}'::jsonb,'{}'::jsonb,'{}'::text[],'{}'::jsonb,
                1000,1048576,5000,
                'active',$3,$3,NOW(),NOW(),NOW()
            )
            "#,
        )
        .bind(Uuid::now_v7())
        .bind(endpoint_id)
        .bind(seller_id)
        .execute(pool)
        .await
        .expect("insert hosted query template");
    }

    let delivery_terms = if matches!(delivery_mode, "api" | "download_and_api") {
        serde_json::json!({"delivery_mode": delivery_mode, "api_provider_mode": "hosted"})
    } else {
        serde_json::json!({"delivery_mode": delivery_mode})
    };

    sqlx::query(
        r#"
        INSERT INTO orders (
            id, order_no, buyer_id, seller_id, listing_id, sales_plan_id, sales_plan_version_id,
            asset_id, asset_version_id, status, currency, total_amount, payable_amount,
            listing_snapshot, sales_plan_snapshot, price_snapshot, license_terms_snapshot,
            delivery_terms_snapshot, expires_at, paid_at, created_at, updated_at
        ) VALUES (
            $1,$2,$3,$4,$5,$6,$7,
            $8,$9,$10::order_status,'CNY',100.000000,100.000000,
            $11,$12,$13,$14,
            $15,NOW() + INTERVAL '1 day',
            CASE WHEN $10 = 'paid' THEN NOW() ELSE NULL END,
            NOW(),NOW()
        )
        "#,
    )
    .bind(order_id)
    .bind(format!("ord-{}", Uuid::now_v7().as_simple()))
    .bind(buyer_id)
    .bind(seller_id)
    .bind(listing_id)
    .bind(sales_plan_id)
    .bind(sales_plan_version_id)
    .bind(asset_id)
    .bind(version_id)
    .bind(status)
    .bind(serde_json::json!({"listing_id": listing_id, "status": "active"}))
    .bind(serde_json::json!({"sales_plan_id": sales_plan_id, "delivery_mode": delivery_mode}))
    .bind(serde_json::json!({"unit_price": "100.000000", "currency": "CNY"}))
    .bind(serde_json::json!({
        "license_scope": "download_once",
        "valid_days": valid_days,
        "download_limit": download_limit,
        "api_call_limit": api_call_limit,
        "api_rate_limit_per_minute": 60
    }))
    .bind(delivery_terms)
    .execute(pool)
    .await
    .expect("insert order");

    sqlx::query(
        r#"
        INSERT INTO order_items (
            id, order_id, listing_id, sales_plan_id, sales_plan_version_id,
            asset_id, asset_version_id, seller_id, quantity, currency,
            unit_price, subtotal_amount, item_snapshot, created_at
        ) VALUES (
            $1,$2,$3,$4,$5,
            $6,$7,$8,1,'CNY',
            100.000000,100.000000,$9,NOW()
        )
        "#,
    )
    .bind(order_item_id)
    .bind(order_id)
    .bind(listing_id)
    .bind(sales_plan_id)
    .bind(sales_plan_version_id)
    .bind(asset_id)
    .bind(version_id)
    .bind(seller_id)
    .bind(serde_json::json!({"quantity": 1, "asset_version_id": version_id}))
    .execute(pool)
    .await
    .expect("insert order item");

    SeededOrder {
        order_id,
        order_item_id,
        buyer_id,
        seller_id,
    }
}

#[tokio::test]
#[serial]
async fn order_paid_issues_license_once_idempotent() {
    let (pool, service, _cfg) = setup().await;
    let seeded = seed_order(
        &pool,
        "paid",
        "download_and_api",
        Some(30),
        Some(2),
        Some(1000),
    )
    .await;

    let source_event_id = Uuid::now_v7();
    let issued = service
        .issue_from_order_paid(OrderPaidEvent {
            source_event_id,
            event_id: source_event_id,
            order_id: seeded.order_id,
            correlation_id: Some(Uuid::now_v7().to_string()),
            request_id: Some(Uuid::now_v7().to_string()),
            actor_user_id: Some(seeded.buyer_id),
        })
        .await
        .expect("issue success");
    assert_eq!(issued, 1);

    let issued_again = service
        .issue_from_order_paid(OrderPaidEvent {
            source_event_id,
            event_id: source_event_id,
            order_id: seeded.order_id,
            correlation_id: Some(Uuid::now_v7().to_string()),
            request_id: Some(Uuid::now_v7().to_string()),
            actor_user_id: Some(seeded.buyer_id),
        })
        .await
        .expect("idempotent");
    assert_eq!(issued_again, 0);

    let license_count: i64 =
        sqlx::query_scalar("SELECT COUNT(1)::bigint FROM licenses WHERE order_item_id = $1")
            .bind(seeded.order_item_id)
            .fetch_one(&pool)
            .await
            .expect("count licenses");
    assert_eq!(license_count, 1);

    let grant_count: i64 =
        sqlx::query_scalar("SELECT COUNT(1)::bigint FROM access_grants WHERE order_item_id = $1")
            .bind(seeded.order_item_id)
            .fetch_one(&pool)
            .await
            .expect("count grants");
    assert_eq!(grant_count, 2);

    let issued_at: Option<OffsetDateTime> =
        sqlx::query_scalar("SELECT issued_at FROM licenses WHERE order_item_id = $1 LIMIT 1")
            .bind(seeded.order_item_id)
            .fetch_one(&pool)
            .await
            .expect("license issued_at");
    assert!(issued_at.is_some(), "active license must have issued_at");
}

#[tokio::test]
#[serial]
async fn non_paid_order_does_not_issue_license() {
    let (pool, service, _cfg) = setup().await;
    let seeded = seed_order(
        &pool,
        "pending_payment",
        "download",
        Some(30),
        Some(2),
        None,
    )
    .await;

    let err = service
        .issue_from_order_paid(OrderPaidEvent {
            source_event_id: Uuid::now_v7(),
            event_id: Uuid::now_v7(),
            order_id: seeded.order_id,
            correlation_id: None,
            request_id: None,
            actor_user_id: None,
        })
        .await
        .expect_err("must fail for non-paid order");

    assert!(matches!(err, AppLicenseError::Unprocessable(_)));

    let license_count: i64 =
        sqlx::query_scalar("SELECT COUNT(1)::bigint FROM licenses WHERE order_id = $1")
            .bind(seeded.order_id)
            .fetch_one(&pool)
            .await
            .expect("count licenses");
    assert_eq!(license_count, 0);
}

#[tokio::test]
#[serial]
async fn suspend_resume_revoke_cascades_to_grants_and_tokens() {
    let (pool, service, _cfg) = setup().await;
    let seeded = seed_order(&pool, "paid", "download", Some(30), Some(3), None).await;
    let admin_id = create_user(&pool, "admin", "license_admin").await;

    let issued = service
        .issue_from_order_paid(OrderPaidEvent {
            source_event_id: Uuid::now_v7(),
            event_id: Uuid::now_v7(),
            order_id: seeded.order_id,
            correlation_id: Some(Uuid::now_v7().to_string()),
            request_id: Some(Uuid::now_v7().to_string()),
            actor_user_id: Some(admin_id),
        })
        .await
        .expect("issue success");
    assert_eq!(issued, 1);

    let license_id: Uuid =
        sqlx::query_scalar("SELECT id FROM licenses WHERE order_item_id = $1 LIMIT 1")
            .bind(seeded.order_item_id)
            .fetch_one(&pool)
            .await
            .expect("license id");
    let issued_at_before_suspend: OffsetDateTime =
        sqlx::query_scalar("SELECT issued_at FROM licenses WHERE id = $1")
            .bind(license_id)
            .fetch_one(&pool)
            .await
            .expect("issued_at before suspend");

    let _token = service
        .create_license_token(
            seeded.buyer_id,
            license_id,
            None,
            domain_license::LicenseTokenType::LicenseAccess,
            vec!["download:read".to_string()],
        )
        .await
        .expect("create token");

    service
        .suspend_license(
            admin_id,
            license_id,
            Some("risk control".to_string()),
            Some(Uuid::now_v7().to_string()),
            Some(Uuid::now_v7().to_string()),
        )
        .await
        .expect("suspend");

    let suspended_grants: i64 = sqlx::query_scalar(
        "SELECT COUNT(1)::bigint FROM access_grants WHERE license_id = $1 AND status = 'suspended'",
    )
    .bind(license_id)
    .fetch_one(&pool)
    .await
    .expect("count suspended grants");
    assert!(suspended_grants >= 1);

    service
        .resume_license(
            admin_id,
            license_id,
            Some("manual resume".to_string()),
            Some(Uuid::now_v7().to_string()),
            Some(Uuid::now_v7().to_string()),
        )
        .await
        .expect("resume");

    let active_grants: i64 = sqlx::query_scalar(
        "SELECT COUNT(1)::bigint FROM access_grants WHERE license_id = $1 AND status = 'active'",
    )
    .bind(license_id)
    .fetch_one(&pool)
    .await
    .expect("count active grants");
    assert!(active_grants >= 1);

    let issued_at_after_resume: OffsetDateTime =
        sqlx::query_scalar("SELECT issued_at FROM licenses WHERE id = $1")
            .bind(license_id)
            .fetch_one(&pool)
            .await
            .expect("issued_at after resume");
    assert_eq!(
        issued_at_after_resume, issued_at_before_suspend,
        "resume should not overwrite original issued_at"
    );

    service
        .revoke_license(
            admin_id,
            license_id,
            Some("policy breach".to_string()),
            Some(Uuid::now_v7().to_string()),
            Some(Uuid::now_v7().to_string()),
        )
        .await
        .expect("revoke");

    let revoked_grants: i64 = sqlx::query_scalar(
        "SELECT COUNT(1)::bigint FROM access_grants WHERE license_id = $1 AND status = 'revoked'",
    )
    .bind(license_id)
    .fetch_one(&pool)
    .await
    .expect("count revoked grants");
    assert!(revoked_grants >= 1);

    let revoked_tokens: i64 = sqlx::query_scalar(
        "SELECT COUNT(1)::bigint FROM license_tokens WHERE license_id = $1 AND status = 'revoked'",
    )
    .bind(license_id)
    .fetch_one(&pool)
    .await
    .expect("count revoked tokens");
    assert!(revoked_tokens >= 1);

    let _ = seeded.seller_id;
}

#[tokio::test]
#[serial]
async fn licenses_valid_range_check_rejects_invalid_update() {
    let (pool, service, _cfg) = setup().await;
    let seeded = seed_order(
        &pool,
        "paid",
        "download_and_api",
        Some(30),
        Some(2),
        Some(1000),
    )
    .await;

    service
        .issue_from_order_paid(OrderPaidEvent {
            source_event_id: Uuid::now_v7(),
            event_id: Uuid::now_v7(),
            order_id: seeded.order_id,
            correlation_id: None,
            request_id: None,
            actor_user_id: Some(seeded.buyer_id),
        })
        .await
        .expect("issue success");

    let err = sqlx::query(
        r#"
        UPDATE licenses
        SET valid_from = NOW() + INTERVAL '2 day',
            valid_until = NOW() + INTERVAL '1 day',
            updated_at = NOW()
        WHERE order_item_id = $1
        "#,
    )
    .bind(seeded.order_item_id)
    .execute(&pool)
    .await
    .expect_err("must reject invalid valid range");

    assert_constraint_violation(err, "licenses_valid_range_ck");
}

#[tokio::test]
#[serial]
async fn licenses_max_downloads_non_negative_check_rejects_invalid_update() {
    let (pool, service, _cfg) = setup().await;
    let seeded = seed_order(&pool, "paid", "download", Some(30), Some(2), None).await;

    service
        .issue_from_order_paid(OrderPaidEvent {
            source_event_id: Uuid::now_v7(),
            event_id: Uuid::now_v7(),
            order_id: seeded.order_id,
            correlation_id: None,
            request_id: None,
            actor_user_id: Some(seeded.buyer_id),
        })
        .await
        .expect("issue success");

    let err = sqlx::query(
        r#"
        UPDATE licenses
        SET max_downloads = -1,
            updated_at = NOW()
        WHERE order_item_id = $1
        "#,
    )
    .bind(seeded.order_item_id)
    .execute(&pool)
    .await
    .expect_err("must reject negative max_downloads");

    assert_constraint_violation(err, "licenses_max_downloads_non_negative_ck");
}

#[tokio::test]
#[serial]
async fn licenses_max_api_calls_non_negative_check_rejects_invalid_update() {
    let (pool, service, _cfg) = setup().await;
    let seeded = seed_order(&pool, "paid", "api", Some(30), None, Some(1000)).await;

    service
        .issue_from_order_paid(OrderPaidEvent {
            source_event_id: Uuid::now_v7(),
            event_id: Uuid::now_v7(),
            order_id: seeded.order_id,
            correlation_id: None,
            request_id: None,
            actor_user_id: Some(seeded.buyer_id),
        })
        .await
        .expect("issue success");

    let err = sqlx::query(
        r#"
        UPDATE licenses
        SET max_api_calls = -1,
            updated_at = NOW()
        WHERE order_item_id = $1
        "#,
    )
    .bind(seeded.order_item_id)
    .execute(&pool)
    .await
    .expect_err("must reject negative max_api_calls");

    assert_constraint_violation(err, "licenses_max_api_calls_non_negative_ck");
}

#[tokio::test]
#[serial]
async fn access_grants_valid_range_check_rejects_invalid_update() {
    let (pool, service, _cfg) = setup().await;
    let seeded = seed_order(
        &pool,
        "paid",
        "download_and_api",
        Some(30),
        Some(2),
        Some(1000),
    )
    .await;

    service
        .issue_from_order_paid(OrderPaidEvent {
            source_event_id: Uuid::now_v7(),
            event_id: Uuid::now_v7(),
            order_id: seeded.order_id,
            correlation_id: None,
            request_id: None,
            actor_user_id: Some(seeded.buyer_id),
        })
        .await
        .expect("issue success");

    let err = sqlx::query(
        r#"
        UPDATE access_grants
        SET valid_from = NOW() + INTERVAL '2 day',
            valid_until = NOW() + INTERVAL '1 day',
            updated_at = NOW()
        WHERE order_item_id = $1
          AND grant_type = 'download'
        "#,
    )
    .bind(seeded.order_item_id)
    .execute(&pool)
    .await
    .expect_err("must reject invalid grant valid range");

    assert_constraint_violation(err, "access_grants_valid_range_ck");
}

#[tokio::test]
#[serial]
async fn access_grants_download_usage_check_rejects_invalid_update() {
    let (pool, service, _cfg) = setup().await;
    let seeded = seed_order(&pool, "paid", "download", Some(30), Some(2), None).await;

    service
        .issue_from_order_paid(OrderPaidEvent {
            source_event_id: Uuid::now_v7(),
            event_id: Uuid::now_v7(),
            order_id: seeded.order_id,
            correlation_id: None,
            request_id: None,
            actor_user_id: Some(seeded.buyer_id),
        })
        .await
        .expect("issue success");

    let err = sqlx::query(
        r#"
        UPDATE access_grants
        SET used_downloads = max_downloads + 1,
            updated_at = NOW()
        WHERE order_item_id = $1
          AND grant_type = 'download'
        "#,
    )
    .bind(seeded.order_item_id)
    .execute(&pool)
    .await
    .expect_err("must reject used_downloads > max_downloads");

    assert_constraint_violation(err, "access_grants_download_usage_ck");
}

#[tokio::test]
#[serial]
async fn access_grants_api_usage_check_rejects_invalid_update() {
    let (pool, service, _cfg) = setup().await;
    let seeded = seed_order(&pool, "paid", "api", Some(30), None, Some(1000)).await;

    service
        .issue_from_order_paid(OrderPaidEvent {
            source_event_id: Uuid::now_v7(),
            event_id: Uuid::now_v7(),
            order_id: seeded.order_id,
            correlation_id: None,
            request_id: None,
            actor_user_id: Some(seeded.buyer_id),
        })
        .await
        .expect("issue success");

    let err = sqlx::query(
        r#"
        UPDATE access_grants
        SET used_api_calls = max_api_calls + 1,
            updated_at = NOW()
        WHERE order_item_id = $1
          AND grant_type = 'api'
        "#,
    )
    .bind(seeded.order_item_id)
    .execute(&pool)
    .await
    .expect_err("must reject used_api_calls > max_api_calls");

    assert_constraint_violation(err, "access_grants_api_usage_ck");
}

#[tokio::test]
#[serial]
async fn license_chain_status_enum_matches_phase9_design_values() {
    let (pool, _service, _cfg) = setup().await;

    let labels: Vec<String> = sqlx::query_scalar(
        r#"
        SELECT e.enumlabel
        FROM pg_enum e
        JOIN pg_type t ON t.oid = e.enumtypid
        WHERE t.typname = 'license_chain_status'
        ORDER BY e.enumsortorder
        "#,
    )
    .fetch_all(&pool)
    .await
    .expect("query enum labels");

    assert_eq!(
        labels,
        vec![
            "not_required".to_string(),
            "pending".to_string(),
            "submitted".to_string(),
            "confirmed".to_string(),
            "failed".to_string(),
            "reorged".to_string(),
            "superseded".to_string(),
        ]
    );
}

#[tokio::test]
#[serial]
async fn license_chain_status_enum_rejects_legacy_issued_value() {
    let (pool, _service, _cfg) = setup().await;
    let err = sqlx::query("SELECT 'issued'::license_chain_status")
        .fetch_one(&pool)
        .await
        .expect_err("legacy issued enum value must be rejected");

    match err {
        SqlxError::Database(db_err) => {
            let msg = db_err.message().to_ascii_lowercase();
            assert!(
                msg.contains("invalid input value for enum license_chain_status"),
                "unexpected error message: {}",
                db_err.message()
            );
        }
        other => panic!("expected enum cast error, got {other:?}"),
    }
}

#[tokio::test]
#[serial]
async fn license_event_type_enum_includes_chain_values() {
    let (pool, _service, _cfg) = setup().await;
    let labels: Vec<String> = sqlx::query_scalar(
        r#"
        SELECT e.enumlabel
        FROM pg_enum e
        JOIN pg_type t ON t.oid = e.enumtypid
        WHERE t.typname = 'license_event_type'
        ORDER BY e.enumsortorder
        "#,
    )
    .fetch_all(&pool)
    .await
    .expect("query license_event_type labels");

    assert!(labels.contains(&"license_chain_sync_requested".to_string()));
    assert!(labels.contains(&"license_chain_synced".to_string()));
    assert!(labels.contains(&"license_chain_failed".to_string()));
}

#[tokio::test]
#[serial]
async fn license_chain_projection_is_driven_by_proof_status_updates() {
    let (pool, _service, cfg) = setup().await;
    let repo = ChainPostgresRepository::new(pool.clone());
    let seeded = seed_order(&pool, "paid", "api", Some(30), None, Some(1000)).await;
    let source_event_id = Uuid::now_v7();
    let license_service = LicenseService::new(
        pool.clone(),
        None,
        cfg.nats.environment.clone(),
        cfg.license.clone(),
    );
    license_service
        .issue_from_order_paid(OrderPaidEvent {
            source_event_id,
            event_id: source_event_id,
            order_id: seeded.order_id,
            correlation_id: Some(Uuid::now_v7().to_string()),
            request_id: Some(Uuid::now_v7().to_string()),
            actor_user_id: Some(seeded.buyer_id),
        })
        .await
        .expect("issue license");

    let license_id: Uuid =
        sqlx::query_scalar("SELECT id FROM licenses WHERE order_item_id = $1 LIMIT 1")
            .bind(seeded.order_item_id)
            .fetch_one(&pool)
            .await
            .expect("fetch license id");

    let proof_id = repo
        .create_license_proof(&CreateLicenseProofInput {
            license_id,
            subject_version: 1,
            proof_type: "license_issued".to_string(),
            proof_hash: "0x1111111111111111111111111111111111111111111111111111111111111111"
                .to_string(),
            payload_hash: "0x2222222222222222222222222222222222222222222222222222222222222222"
                .to_string(),
            idempotency_key: format!("test-proof:{license_id}"),
        })
        .await
        .expect("create license proof");

    let row = sqlx::query(
        "SELECT current_chain_proof_id, chain_status::text AS chain_status FROM licenses WHERE id=$1",
    )
    .bind(license_id)
    .fetch_one(&pool)
    .await
    .expect("select pending projection");
    assert_eq!(
        row.get::<Option<Uuid>, _>("current_chain_proof_id"),
        Some(proof_id)
    );
    assert_eq!(row.get::<String, _>("chain_status"), "pending");

    repo.mark_proof_submitted(
        proof_id,
        31337,
        "0x0000000000000000000000000000000000000001",
        "0xaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
    )
    .await
    .expect("mark proof submitted");

    let row = sqlx::query("SELECT chain_status::text AS chain_status FROM licenses WHERE id=$1")
        .bind(license_id)
        .fetch_one(&pool)
        .await
        .expect("select submitted projection");
    assert_eq!(row.get::<String, _>("chain_status"), "submitted");

    repo.mark_proof_confirmed(
        proof_id,
        123,
        Some("0xbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"),
        1,
    )
    .await
    .expect("mark proof confirmed");

    let row = sqlx::query("SELECT chain_status::text AS chain_status FROM licenses WHERE id=$1")
        .bind(license_id)
        .fetch_one(&pool)
        .await
        .expect("select confirmed projection");
    assert_eq!(row.get::<String, _>("chain_status"), "confirmed");

    let failed_seeded = seed_order(&pool, "paid", "api", Some(30), None, Some(1000)).await;
    let failed_source_event_id = Uuid::now_v7();
    license_service
        .issue_from_order_paid(OrderPaidEvent {
            source_event_id: failed_source_event_id,
            event_id: failed_source_event_id,
            order_id: failed_seeded.order_id,
            correlation_id: Some(Uuid::now_v7().to_string()),
            request_id: Some(Uuid::now_v7().to_string()),
            actor_user_id: Some(failed_seeded.buyer_id),
        })
        .await
        .expect("issue failed-branch license");
    let failed_license_id: Uuid =
        sqlx::query_scalar("SELECT id FROM licenses WHERE order_item_id = $1 LIMIT 1")
            .bind(failed_seeded.order_item_id)
            .fetch_one(&pool)
            .await
            .expect("fetch failed-branch license id");
    let failed_proof_id = repo
        .create_license_proof(&CreateLicenseProofInput {
            license_id: failed_license_id,
            subject_version: 1,
            proof_type: "license_issued".to_string(),
            proof_hash: "0x3333333333333333333333333333333333333333333333333333333333333333"
                .to_string(),
            payload_hash: "0x4444444444444444444444444444444444444444444444444444444444444444"
                .to_string(),
            idempotency_key: format!("test-proof-failed:{failed_license_id}"),
        })
        .await
        .expect("create failed proof");
    repo.mark_proof_failed(failed_proof_id, "reverted", "reverted")
        .await
        .expect("mark proof failed");

    let row = sqlx::query("SELECT chain_status::text AS chain_status FROM licenses WHERE id=$1")
        .bind(failed_license_id)
        .fetch_one(&pool)
        .await
        .expect("select failed projection");
    assert_eq!(row.get::<String, _>("chain_status"), "failed");
}

#[tokio::test]
#[serial]
async fn license_proof_superseded_and_reorged_update_projection() {
    let (pool, _service, cfg) = setup().await;
    let repo = ChainPostgresRepository::new(pool.clone());
    let seeded = seed_order(&pool, "paid", "api", Some(30), None, Some(1000)).await;
    let source_event_id = Uuid::now_v7();
    let license_service = LicenseService::new(
        pool.clone(),
        None,
        cfg.nats.environment.clone(),
        cfg.license.clone(),
    );
    license_service
        .issue_from_order_paid(OrderPaidEvent {
            source_event_id,
            event_id: source_event_id,
            order_id: seeded.order_id,
            correlation_id: Some(Uuid::now_v7().to_string()),
            request_id: Some(Uuid::now_v7().to_string()),
            actor_user_id: Some(seeded.buyer_id),
        })
        .await
        .expect("issue license");

    let license_id: Uuid =
        sqlx::query_scalar("SELECT id FROM licenses WHERE order_item_id = $1 LIMIT 1")
            .bind(seeded.order_item_id)
            .fetch_one(&pool)
            .await
            .expect("fetch license id");

    let first_proof_id = repo
        .create_license_proof(&CreateLicenseProofInput {
            license_id,
            subject_version: 1,
            proof_type: "license_issued".to_string(),
            proof_hash: "0x5555555555555555555555555555555555555555555555555555555555555555"
                .to_string(),
            payload_hash: "0x6666666666666666666666666666666666666666666666666666666666666666"
                .to_string(),
            idempotency_key: format!("test-proof-superseded-1:{license_id}"),
        })
        .await
        .expect("create first proof");
    repo.mark_proof_submitted(
        first_proof_id,
        31337,
        "0x0000000000000000000000000000000000000001",
        "0xcccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc",
    )
    .await
    .expect("mark first proof submitted");
    repo.mark_proof_confirmed(
        first_proof_id,
        456,
        Some("0xdddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddd"),
        1,
    )
    .await
    .expect("mark first proof confirmed");

    let second_proof_id = repo
        .create_license_proof(&CreateLicenseProofInput {
            license_id,
            subject_version: 2,
            proof_type: "license_issued".to_string(),
            proof_hash: "0x7777777777777777777777777777777777777777777777777777777777777777"
                .to_string(),
            payload_hash: "0x8888888888888888888888888888888888888888888888888888888888888888"
                .to_string(),
            idempotency_key: format!("test-proof-superseded-2:{license_id}"),
        })
        .await
        .expect("create second proof");

    let license_row = sqlx::query(
        "SELECT current_chain_proof_id, chain_status::text AS chain_status FROM licenses WHERE id = $1",
    )
    .bind(license_id)
    .fetch_one(&pool)
    .await
    .expect("select license projection after second proof");
    assert_eq!(
        license_row.get::<Option<Uuid>, _>("current_chain_proof_id"),
        Some(second_proof_id)
    );
    assert_eq!(license_row.get::<String, _>("chain_status"), "pending");

    let first_status: String =
        sqlx::query_scalar("SELECT status FROM chain_proof_records WHERE id = $1")
            .bind(first_proof_id)
            .fetch_one(&pool)
            .await
            .expect("select first proof status");
    assert_eq!(first_status, "superseded");

    let superseded_event: String = sqlx::query_scalar(
        r#"
        SELECT to_status
        FROM chain_proof_status_events
        WHERE proof_id = $1
        ORDER BY created_at DESC
        LIMIT 1
        "#,
    )
    .bind(first_proof_id)
    .fetch_one(&pool)
    .await
    .expect("select superseded event");
    assert_eq!(superseded_event, "superseded");

    repo.mark_proof_submitted(
        second_proof_id,
        31337,
        "0x0000000000000000000000000000000000000001",
        "0xeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee",
    )
    .await
    .expect("mark second proof submitted");
    repo.mark_proof_confirmed(
        second_proof_id,
        789,
        Some("0xffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff"),
        1,
    )
    .await
    .expect("mark second proof confirmed");
    repo.mark_proof_reorged(
        second_proof_id,
        "chain_reorg",
        Some("receipt_missing_after_confirmation"),
    )
    .await
    .expect("mark second proof reorged");

    let license_row =
        sqlx::query("SELECT chain_status::text AS chain_status FROM licenses WHERE id = $1")
            .bind(license_id)
            .fetch_one(&pool)
            .await
            .expect("select license reorged projection");
    assert_eq!(license_row.get::<String, _>("chain_status"), "reorged");

    let reorged_row = sqlx::query(
        "SELECT status, error_code, error_message FROM chain_proof_records WHERE id = $1",
    )
    .bind(second_proof_id)
    .fetch_one(&pool)
    .await
    .expect("select reorged proof row");
    assert_eq!(reorged_row.get::<String, _>("status"), "reorged");
    assert_eq!(
        reorged_row.get::<Option<String>, _>("error_code"),
        Some("chain_reorg".to_string())
    );
    assert_eq!(
        reorged_row.get::<Option<String>, _>("error_message"),
        Some("receipt_missing_after_confirmation".to_string())
    );
}

#[tokio::test]
#[serial]
async fn license_event_type_enum_accepts_chain_synced_value() {
    let (pool, _service, _cfg) = setup().await;
    let value: String =
        sqlx::query_scalar("SELECT 'license_chain_synced'::license_event_type::text")
            .fetch_one(&pool)
            .await
            .expect("chain synced enum value must be accepted");
    assert_eq!(value, "license_chain_synced");
}

#[tokio::test]
#[serial]
async fn issue_from_order_paid_uses_postgres_advisory_lock_when_redis_missing() {
    let (pool, service, _cfg) = setup().await;
    let seeded = seed_order(&pool, "paid", "download", Some(30), Some(2), None).await;

    let mut blocker_tx = pool.begin().await.expect("begin lock tx");
    let locked: bool = sqlx::query_scalar("SELECT pg_try_advisory_xact_lock($1)")
        .bind(issue_advisory_lock_key(seeded.order_id))
        .fetch_one(&mut *blocker_tx)
        .await
        .expect("acquire advisory lock");
    assert!(locked);

    let issued = service
        .issue_from_order_paid(OrderPaidEvent {
            source_event_id: Uuid::now_v7(),
            event_id: Uuid::now_v7(),
            order_id: seeded.order_id,
            correlation_id: None,
            request_id: None,
            actor_user_id: Some(seeded.buyer_id),
        })
        .await
        .expect("advisory lock contention should degrade to no-op");
    assert_eq!(issued, 0);

    blocker_tx.rollback().await.expect("rollback lock tx");
}

#[derive(Debug, Serialize)]
struct ApiKeyAuthCacheEntryFixture {
    key_id: Uuid,
    buyer_id: Uuid,
    grant_id: Uuid,
    license_id: Uuid,
    expires_at: Option<OffsetDateTime>,
    license_revocation_version: i64,
    grant_revocation_version: i64,
    api_key_revocation_version: i64,
}

#[tokio::test]
#[serial]
async fn revoked_api_key_cannot_bypass_auth_with_stale_cache_entry() {
    let (pool, service, cfg, redis) = setup_with_redis().await;
    let seeded = seed_order(&pool, "paid", "api", Some(30), None, Some(100)).await;

    service
        .issue_from_order_paid(OrderPaidEvent {
            source_event_id: Uuid::now_v7(),
            event_id: Uuid::now_v7(),
            order_id: seeded.order_id,
            correlation_id: Some(Uuid::now_v7().to_string()),
            request_id: Some(Uuid::now_v7().to_string()),
            actor_user_id: Some(seeded.buyer_id),
        })
        .await
        .expect("issue license");

    let (grant_id, license_id): (Uuid, Uuid) = sqlx::query_as(
        "SELECT id, license_id FROM access_grants WHERE order_item_id = $1 AND grant_type = 'api'::access_grant_type LIMIT 1",
    )
    .bind(seeded.order_item_id)
    .fetch_one(&pool)
    .await
    .expect("fetch api grant");

    let created = service
        .create_api_access_key(seeded.buyer_id, grant_id, "k1".to_string(), None)
        .await
        .expect("create api key");
    let key_hash = hash_api_key(cfg.license.token.pepper.expose_secret(), &created.key);

    service
        .revoke_api_access_key(seeded.buyer_id, grant_id, created.id)
        .await
        .expect("revoke api key");

    let key_rev_key = format!("api_access_key:{}:revocation_version", created.id);
    let key_rev = redis
        .get_string(&key_rev_key)
        .await
        .expect("read key version")
        .expect("key version exists")
        .parse::<i64>()
        .expect("key version integer");
    assert!(key_rev >= 1);

    let cache_key = format!("access:api_key:auth:{key_hash}");
    let stale = ApiKeyAuthCacheEntryFixture {
        key_id: created.id,
        buyer_id: seeded.buyer_id,
        grant_id,
        license_id,
        expires_at: None,
        license_revocation_version: 0,
        grant_revocation_version: 0,
        api_key_revocation_version: 0,
    };
    redis
        .set_json(&cache_key, &stale)
        .await
        .expect("seed stale auth cache");

    let err = service
        .invoke_gateway(
            &created.key,
            app_license::GatewayInvokeInput {
                endpoint_key: "test_hosted".to_string(),
                method: "POST".to_string(),
                query: serde_json::json!({}),
                body: serde_json::json!({}),
                request_headers: vec![],
                request_ip: None,
                user_agent: None,
                request_id: Some(Uuid::now_v7().to_string()),
                idempotency_key: None,
            },
        )
        .await
        .expect_err("revoked key must be rejected");
    assert!(matches!(err, AppLicenseError::Unauthorized));

    let cached = redis
        .get_string(&cache_key)
        .await
        .expect("read cache after auth");
    assert!(cached.is_none(), "stale cache should be evicted");
}

#[tokio::test]
#[serial]
async fn hosted_gateway_rejects_when_no_active_template() {
    let (pool, service, _cfg) = setup().await;
    let seeded = seed_order(&pool, "paid", "api", Some(30), None, Some(100)).await;

    service
        .issue_from_order_paid(OrderPaidEvent {
            source_event_id: Uuid::now_v7(),
            event_id: Uuid::now_v7(),
            order_id: seeded.order_id,
            correlation_id: Some(Uuid::now_v7().to_string()),
            request_id: Some(Uuid::now_v7().to_string()),
            actor_user_id: Some(seeded.buyer_id),
        })
        .await
        .expect("issue license");

    let grant_id: Uuid = sqlx::query_scalar(
        "SELECT id FROM access_grants WHERE order_item_id = $1 AND grant_type = 'api'::access_grant_type LIMIT 1",
    )
    .bind(seeded.order_item_id)
    .fetch_one(&pool)
    .await
    .expect("fetch api grant");

    let created = service
        .create_api_access_key(seeded.buyer_id, grant_id, "k-hosted".to_string(), None)
        .await
        .expect("create api key");

    let endpoint_id: Uuid = sqlx::query_scalar(
        "SELECT id FROM api_endpoint_specs WHERE seller_id = $1 ORDER BY created_at DESC LIMIT 1",
    )
    .bind(seeded.seller_id)
    .fetch_one(&pool)
    .await
    .expect("fetch hosted endpoint");

    sqlx::query(
        r#"
        UPDATE api_hosted_query_templates
        SET status = 'suspended', updated_at = NOW()
        WHERE endpoint_id = $1
        "#,
    )
    .bind(endpoint_id)
    .execute(&pool)
    .await
    .expect("suspend hosted template");

    let err = service
        .invoke_gateway(
            &created.key,
            app_license::GatewayInvokeInput {
                endpoint_key: "test_hosted".to_string(),
                method: "POST".to_string(),
                query: serde_json::json!({}),
                body: serde_json::json!({}),
                request_headers: vec![],
                request_ip: None,
                user_agent: None,
                request_id: Some(Uuid::now_v7().to_string()),
                idempotency_key: None,
            },
        )
        .await
        .expect_err("missing active template must be rejected");

    assert!(
        matches!(err, AppLicenseError::Unprocessable(msg) if msg.contains("hosted template is not active"))
    );
}

#[tokio::test]
#[serial]
async fn proxy_gateway_rejects_when_no_active_policy() {
    let (pool, service, _cfg) = setup().await;
    let seeded = seed_order(&pool, "paid", "api", Some(30), None, Some(100)).await;

    let (endpoint_id, provider_connection_id): (Uuid, Uuid) = sqlx::query_as(
        "SELECT id, provider_connection_id FROM api_endpoint_specs WHERE seller_id = $1 ORDER BY created_at DESC LIMIT 1",
    )
    .bind(seeded.seller_id)
    .fetch_one(&pool)
    .await
    .expect("fetch seeded endpoint");

    sqlx::query(
        r#"
        UPDATE api_provider_connections
        SET provider_mode = 'proxy', base_url = 'http://127.0.0.1:18081', updated_at = NOW()
        WHERE id = $1
        "#,
    )
    .bind(provider_connection_id)
    .execute(&pool)
    .await
    .expect("switch provider mode");

    sqlx::query(
        r#"
        UPDATE api_endpoint_specs
        SET endpoint_key = 'test_proxy',
            provider_mode = 'proxy',
            public_path = '/test/proxy',
            method = 'GET',
            updated_at = NOW()
        WHERE id = $1
        "#,
    )
    .bind(endpoint_id)
    .execute(&pool)
    .await
    .expect("switch endpoint mode");

    sqlx::query(
        r#"
        INSERT INTO api_proxy_policies (
            id, endpoint_id, policy_version, provider_connection_id,
            upstream_method, upstream_path, request_schema, response_schema,
            allowed_query_params, allowed_request_headers, blocked_request_headers,
            timeout_ms, max_request_bytes, max_response_bytes,
            retry_policy, circuit_breaker_policy,
            status, created_by, reviewed_by, reviewed_at, created_at, updated_at
        ) VALUES (
            $1, $2, 1, $3,
            'GET', '/proxy/echo', '{}'::jsonb, '{}'::jsonb,
            '{}'::text[], '{}'::text[], ARRAY['host','authorization','x-forwarded-for','x-real-ip'],
            500, 10240, 10240,
            '{"enabled":false}'::jsonb, '{"enabled":false}'::jsonb,
            'active', $4, $4, NOW(), NOW(), NOW()
        )
        "#,
    )
    .bind(Uuid::now_v7())
    .bind(endpoint_id)
    .bind(provider_connection_id)
    .bind(seeded.seller_id)
    .execute(&pool)
    .await
    .expect("insert proxy policy");

    sqlx::query("UPDATE api_hosted_query_templates SET status='suspended', updated_at=NOW() WHERE endpoint_id=$1")
        .bind(endpoint_id)
        .execute(&pool)
        .await
        .expect("suspend hosted template");

    sqlx::query(
        "UPDATE orders SET delivery_terms_snapshot = $2::jsonb, updated_at = NOW() WHERE id = $1",
    )
    .bind(seeded.order_id)
    .bind(serde_json::json!({
        "delivery_mode": "api",
        "api_provider_mode": "proxy"
    }))
    .execute(&pool)
    .await
    .expect("switch order delivery terms to proxy");

    service
        .issue_from_order_paid(OrderPaidEvent {
            source_event_id: Uuid::now_v7(),
            event_id: Uuid::now_v7(),
            order_id: seeded.order_id,
            correlation_id: Some(Uuid::now_v7().to_string()),
            request_id: Some(Uuid::now_v7().to_string()),
            actor_user_id: Some(seeded.buyer_id),
        })
        .await
        .expect("issue license");

    let grant_id: Uuid = sqlx::query_scalar(
        "SELECT id FROM access_grants WHERE order_item_id = $1 AND grant_type = 'api'::access_grant_type LIMIT 1",
    )
    .bind(seeded.order_item_id)
    .fetch_one(&pool)
    .await
    .expect("fetch api grant");

    let created = service
        .create_api_access_key(seeded.buyer_id, grant_id, "k-proxy".to_string(), None)
        .await
        .expect("create api key");

    sqlx::query(
        "UPDATE api_proxy_policies SET status='suspended', updated_at=NOW() WHERE endpoint_id=$1",
    )
    .bind(endpoint_id)
    .execute(&pool)
    .await
    .expect("suspend active policy");

    let err = service
        .invoke_gateway(
            &created.key,
            app_license::GatewayInvokeInput {
                endpoint_key: "test_proxy".to_string(),
                method: "GET".to_string(),
                query: serde_json::json!({}),
                body: serde_json::json!({}),
                request_headers: vec![],
                request_ip: None,
                user_agent: None,
                request_id: Some(Uuid::now_v7().to_string()),
                idempotency_key: None,
            },
        )
        .await
        .expect_err("missing active proxy policy must be rejected");

    assert!(
        matches!(err, AppLicenseError::Unprocessable(msg) if msg.contains("proxy policy is not active"))
    );
}

#[tokio::test]
#[serial]
async fn download_session_status_allows_streaming() {
    let (pool, service, _cfg) = setup().await;
    let seeded = seed_order(&pool, "paid", "download", Some(30), Some(2), None).await;

    service
        .issue_from_order_paid(OrderPaidEvent {
            source_event_id: Uuid::now_v7(),
            event_id: Uuid::now_v7(),
            order_id: seeded.order_id,
            correlation_id: Some(Uuid::now_v7().to_string()),
            request_id: Some(Uuid::now_v7().to_string()),
            actor_user_id: Some(seeded.buyer_id),
        })
        .await
        .expect("issue license");

    let (grant_id, entitlement_id): (Uuid, Uuid) = sqlx::query_as(
        r#"
        SELECT g.id, e.id
        FROM access_grants g
        JOIN download_entitlements e ON e.grant_id = g.id
        WHERE g.order_item_id = $1
          AND g.grant_type = 'download'::access_grant_type
        LIMIT 1
        "#,
    )
    .bind(seeded.order_item_id)
    .fetch_one(&pool)
    .await
    .expect("fetch download grant + entitlement");

    let _token = service
        .issue_download_token(
            seeded.buyer_id,
            grant_id,
            entitlement_id,
            Some("127.0.0.1".to_string()),
            Some("integration-test".to_string()),
            Some(Uuid::now_v7().to_string()),
        )
        .await
        .expect("issue download token");

    let session_id: Uuid = sqlx::query_scalar(
        r#"
        SELECT id
        FROM delivery_download_sessions
        WHERE grant_id = $1 AND entitlement_id = $2
        ORDER BY created_at DESC
        LIMIT 1
        "#,
    )
    .bind(grant_id)
    .bind(entitlement_id)
    .fetch_one(&pool)
    .await
    .expect("fetch download session");

    sqlx::query(
        "UPDATE delivery_download_sessions SET status='streaming', updated_at=NOW() WHERE id=$1",
    )
    .bind(session_id)
    .execute(&pool)
    .await
    .expect("streaming status should be allowed by CHECK constraint");

    let status: String =
        sqlx::query_scalar("SELECT status FROM delivery_download_sessions WHERE id=$1")
            .bind(session_id)
            .fetch_one(&pool)
            .await
            .expect("fetch updated status");
    assert_eq!(status, "streaming");
}

#[tokio::test]
#[serial]
async fn seller_can_list_provider_connections_and_endpoints() {
    let (pool, service, _cfg) = setup().await;
    let seeded = seed_order(&pool, "paid", "api", Some(30), None, Some(100)).await;

    service
        .issue_from_order_paid(OrderPaidEvent {
            source_event_id: Uuid::now_v7(),
            event_id: Uuid::now_v7(),
            order_id: seeded.order_id,
            correlation_id: Some(Uuid::now_v7().to_string()),
            request_id: Some(Uuid::now_v7().to_string()),
            actor_user_id: Some(seeded.buyer_id),
        })
        .await
        .expect("issue license");

    let providers = service
        .list_api_provider_connections_for_seller(seeded.seller_id, None)
        .await
        .expect("list providers");
    assert!(
        !providers.is_empty(),
        "expected at least one provider connection"
    );

    let endpoints = service
        .list_api_endpoint_specs_for_seller(seeded.seller_id, providers[0].id)
        .await
        .expect("list endpoints");
    assert!(!endpoints.is_empty(), "expected at least one endpoint");
}

#[tokio::test]
#[serial]
async fn admin_listing_interfaces_return_delivery_api_and_usage_rows() {
    let (pool, service, _cfg) = setup().await;
    let seeded = seed_order(
        &pool,
        "paid",
        "download_and_api",
        Some(30),
        Some(5),
        Some(50),
    )
    .await;

    service
        .issue_from_order_paid(OrderPaidEvent {
            source_event_id: Uuid::now_v7(),
            event_id: Uuid::now_v7(),
            order_id: seeded.order_id,
            correlation_id: Some(Uuid::now_v7().to_string()),
            request_id: Some(Uuid::now_v7().to_string()),
            actor_user_id: Some(seeded.buyer_id),
        })
        .await
        .expect("issue license");

    let download_grant_id: Uuid = sqlx::query_scalar(
        "SELECT id FROM access_grants WHERE order_item_id = $1 AND grant_type = 'download'::access_grant_type LIMIT 1",
    )
    .bind(seeded.order_item_id)
    .fetch_one(&pool)
    .await
    .expect("fetch download grant");
    let api_grant_id: Uuid = sqlx::query_scalar(
        "SELECT id FROM access_grants WHERE order_item_id = $1 AND grant_type = 'api'::access_grant_type LIMIT 1",
    )
    .bind(seeded.order_item_id)
    .fetch_one(&pool)
    .await
    .expect("fetch api grant");
    let entitlement_id: Uuid =
        sqlx::query_scalar("SELECT id FROM download_entitlements WHERE grant_id = $1 LIMIT 1")
            .bind(download_grant_id)
            .fetch_one(&pool)
            .await
            .expect("fetch download entitlement");
    let api_entitlement_id: Uuid =
        sqlx::query_scalar("SELECT id FROM api_entitlements WHERE grant_id = $1 LIMIT 1")
            .bind(api_grant_id)
            .fetch_one(&pool)
            .await
            .expect("fetch api entitlement");
    let endpoint_id: Uuid = sqlx::query_scalar(
        "SELECT id FROM api_endpoint_specs WHERE seller_id = $1 ORDER BY created_at DESC LIMIT 1",
    )
    .bind(seeded.seller_id)
    .fetch_one(&pool)
    .await
    .expect("fetch endpoint");

    let download_log_id = Uuid::now_v7();
    let download_request_id = Uuid::now_v7().to_string();
    sqlx::query(
        r#"
        INSERT INTO delivery_download_access_logs (
            id, grant_id, entitlement_id, buyer_id, seller_id, asset_id, asset_version_id,
            request_id, status, bytes_sent, method, path, http_status, created_at
        ) VALUES (
            $1,$2,$3,$4,$5,
            (SELECT asset_id FROM access_grants WHERE id=$2),
            (SELECT asset_version_id FROM access_grants WHERE id=$2),
            $6,'completed',1024,'GET','/api/v1/delivery/downloads/{token}',200,NOW()
        )
        "#,
    )
    .bind(download_log_id)
    .bind(download_grant_id)
    .bind(entitlement_id)
    .bind(seeded.buyer_id)
    .bind(seeded.seller_id)
    .bind(download_request_id.clone())
    .execute(&pool)
    .await
    .expect("insert delivery log");

    let api_log_id = Uuid::now_v7();
    let api_request_id = Uuid::now_v7().to_string();
    sqlx::query(
        r#"
        INSERT INTO api_call_access_logs (
            id, request_id, grant_id, entitlement_id, endpoint_id, buyer_id, seller_id,
            asset_id, provider_mode, method, path, status, http_status, charged, charge_units,
            rows_returned, bytes_returned, latency_ms, created_at, completed_at
        ) VALUES (
            $1,$2,$3,$4,$5,$6,$7,
            (SELECT asset_id FROM access_grants WHERE id=$3),
            'hosted','POST','/api/v1/gateway/apis/test_hosted','completed',200,true,1,
            10,1024,12,NOW(),NOW()
        )
        "#,
    )
    .bind(api_log_id)
    .bind(api_request_id.clone())
    .bind(api_grant_id)
    .bind(api_entitlement_id)
    .bind(endpoint_id)
    .bind(seeded.buyer_id)
    .bind(seeded.seller_id)
    .execute(&pool)
    .await
    .expect("insert api log");

    let usage_id = Uuid::now_v7();
    let usage_event_id = format!("evt_{}", Uuid::now_v7().as_simple());
    sqlx::query(
        r#"
        INSERT INTO usage_events (
            id, event_id, event_type, subject_type, subject_id, buyer_id, seller_id, asset_id, grant_id,
            usage_unit, usage_value, source, request_id, occurred_at, payload, exported_to_metering, created_at
        ) VALUES (
            $1,$2,'api.call.completed','access_grant',$3,$4,$5,(SELECT asset_id FROM access_grants WHERE id=$3),$3,
            'api_call',1,'gateway',$6,NOW(),$7::jsonb,false,NOW()
        )
        "#,
    )
    .bind(usage_id)
    .bind(usage_event_id)
    .bind(api_grant_id)
    .bind(seeded.buyer_id)
    .bind(seeded.seller_id)
    .bind(api_request_id)
    .bind(serde_json::json!({"rows_returned":10,"endpoint_id":endpoint_id}))
    .execute(&pool)
    .await
    .expect("insert usage event");

    let admin_download_logs = service
        .list_download_access_logs_admin(
            1,
            20,
            Some(download_grant_id),
            Some(seeded.buyer_id),
            None,
            None,
        )
        .await
        .expect("list admin download logs");
    assert!(
        admin_download_logs.iter().any(|v| v.id == download_log_id),
        "inserted delivery log should be returned"
    );

    let admin_api_logs = service
        .list_api_call_access_logs_admin(
            1,
            20,
            Some(api_grant_id),
            Some(endpoint_id),
            Some(seeded.buyer_id),
            Some(seeded.seller_id),
            Some("completed".to_string()),
        )
        .await
        .expect("list admin api logs");
    assert!(
        admin_api_logs.iter().any(|v| v.id == api_log_id),
        "inserted api log should be returned"
    );

    let usage_events = service
        .list_usage_events_admin(
            1,
            20,
            Some(api_grant_id),
            Some(seeded.buyer_id),
            Some(seeded.seller_id),
            None,
            Some("api.call.completed".to_string()),
        )
        .await
        .expect("list usage events");
    assert!(
        usage_events.iter().any(|v| v.id == usage_id),
        "inserted usage event should be returned"
    );
}
