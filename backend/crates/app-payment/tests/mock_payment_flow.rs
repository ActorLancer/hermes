use app_assets::{
    AssetRepository, BillingModel, CreateListingRequest, CreateSalesPlanRequest, DeliveryMode,
    LicenseScope, ListingVisibility, NewAssetInput, NewAssetVersionInput, SalesPlanStatus,
};
use app_auth::{NewUserRecord, UserRepository};
use app_payment::{AppPaymentError, CreateOrderRequest, PaymentService};
use domain_user::UserRole;
use infra_config::AppConfig;
use infra_db::{connect_database, run_migrations};
use infra_persistence::{SqlxAuthRepositories, WalletInitSettings};
use rust_decimal::Decimal;
use serial_test::serial;
use sqlx::PgPool;
use time::OffsetDateTime;
use tokio::sync::OnceCell;
use uuid::Uuid;

static TEST_DB_MIGRATIONS: OnceCell<()> = OnceCell::const_new();

#[derive(Clone)]
struct TestCtx {
    pool: PgPool,
    repo: SqlxAuthRepositories,
    service: PaymentService,
    cfg: AppConfig,
}

async fn setup() -> TestCtx {
    let mut cfg = AppConfig::load().expect("config should load");
    // Keep payment tests deterministic even when other workspace tests mutate env vars.
    cfg.payment.default_provider = "mock".to_string();
    cfg.payment.order_ttl_minutes = 30;
    cfg.payment.payment_ttl_minutes = 30;
    cfg.payment.currency = "CNY".to_string();
    cfg.payment.enable_audit_log = true;
    cfg.payment.enable_outbox = true;
    cfg.payment.mock.enabled = true;
    cfg.payment.mock.auto_confirm = true;
    cfg.payment.mock.require_sufficient_balance = true;
    cfg.payment.mock.allow_negative_balance = false;
    cfg.payment.mock.buyer_default_balance = "100000.00".to_string();
    cfg.payment.mock.seller_default_balance = "0.00".to_string();
    cfg.payment.mock.admin_default_balance = "0.00".to_string();
    cfg.payment.mock.platform_fee_rate = "0.0000".to_string();
    cfg.payment.mock.create_wallet_on_register = true;
    let db = connect_database(&cfg.database)
        .await
        .expect("db connect should work");
    TEST_DB_MIGRATIONS
        .get_or_init(|| async {
            run_migrations(&db.orm)
                .await
                .expect("migrations should run");
        })
        .await;

    let pool = db.sqlx.expect("sqlx pool should exist");
    let repo = SqlxAuthRepositories::new(pool.clone()).with_wallet_init(WalletInitSettings {
        create_wallet_on_register: cfg.payment.mock.create_wallet_on_register,
        currency: cfg.payment.currency.to_ascii_uppercase(),
        buyer_default_balance: cfg
            .payment
            .mock
            .buyer_default_balance
            .parse::<Decimal>()
            .expect("valid buyer default balance"),
        seller_default_balance: cfg
            .payment
            .mock
            .seller_default_balance
            .parse::<Decimal>()
            .expect("valid seller default balance"),
        admin_default_balance: cfg
            .payment
            .mock
            .admin_default_balance
            .parse::<Decimal>()
            .expect("valid admin default balance"),
    });

    let service = PaymentService {
        pool: pool.clone(),
        redis: None,
        env: cfg.nats.environment.clone(),
        config: cfg.payment.clone(),
    };

    TestCtx {
        pool,
        repo,
        service,
        cfg,
    }
}

fn uniq(prefix: &str) -> String {
    format!("{prefix}-{}", Uuid::now_v7())
}

async fn create_user(repo: &SqlxAuthRepositories, role: UserRole, label: &str) -> Uuid {
    let email = format!("{}@example.com", uniq(label));
    repo.create_user(NewUserRecord {
        username: uniq(label),
        email: email.clone(),
        email_normalized: email,
        display_name: format!("{label} user"),
        role,
        email_verified_at: OffsetDateTime::now_utc(),
    })
    .await
    .expect("create user should succeed")
    .id
}

async fn seed_active_public_listing_and_plan(
    repo: &SqlxAuthRepositories,
    pool: &PgPool,
    price_amount: &str,
) -> (Uuid, Uuid, Uuid, Uuid, Uuid, Uuid) {
    let seller_id = create_user(repo, UserRole::Seller, "pay-seller").await;

    let asset = repo
        .create_asset(NewAssetInput {
            owner_user_id: seller_id,
            title: "Pay Asset".to_string(),
            slug: uniq("pay-asset"),
            description: Some("asset for payment tests".to_string()),
            category: Some("finance".to_string()),
            tags: vec!["payment".to_string()],
        })
        .await
        .expect("create asset should succeed");

    let version = repo
        .create_version(NewAssetVersionInput {
            asset_id: asset.id,
            created_by: seller_id,
            version_label: Some("v1".to_string()),
        })
        .await
        .expect("create version should succeed");

    sqlx::query(
        r#"
        UPDATE data_assets
        SET status='approved', review_status='approved', current_version_id=$2, approved_at=NOW(), updated_at=NOW()
        WHERE id=$1
        "#,
    )
    .bind(asset.id)
    .bind(version.id)
    .execute(pool)
    .await
    .expect("update asset approved");

    sqlx::query(
        r#"
        UPDATE data_asset_versions
        SET status='approved',
            content_fingerprint='content-hash-v1',
            schema_fingerprint='schema-hash-v1',
            row_count=100,
            table_count=2,
            updated_at=NOW()
        WHERE id=$1
        "#,
    )
    .bind(version.id)
    .execute(pool)
    .await
    .expect("update version approved");

    let listing = repo
        .create_listing(
            seller_id,
            CreateListingRequest {
                asset_id: asset.id,
                asset_version_id: version.id,
                title: "Payment Listing".to_string(),
                slug: uniq("pay-listing"),
                summary: "listing summary".to_string(),
                description: Some("desc".to_string()),
                visibility: ListingVisibility::Private,
                category_id: None,
                tags: vec!["tag".to_string()],
                cover_object_key: None,
            },
            Some(format!("idem-listing-{}", Uuid::now_v7())),
            Some(format!("req-{}", Uuid::now_v7())),
            Some(format!("corr-{}", Uuid::now_v7())),
        )
        .await
        .expect("create listing should succeed");

    let sales_plan = repo
        .create_sales_plan(
            seller_id,
            listing.id,
            CreateSalesPlanRequest {
                name: "P6 One-time".to_string(),
                description: Some("plan".to_string()),
                billing_model: BillingModel::OneTime,
                license_scope: LicenseScope::DownloadOnce,
                delivery_mode: DeliveryMode::Download,
                currency: "CNY".to_string(),
                price_amount: price_amount.to_string(),
                valid_days: Some(30),
                download_limit: Some(10),
                api_call_limit: Some(1000),
                api_rate_limit_per_minute: Some(30),
                min_purchase_quantity: Some(1),
                max_purchase_quantity: Some(5),
                terms: serde_json::json!({
                    "license": {"grant": "single"},
                    "delivery": {"mode": "download"}
                }),
            },
            Some(format!("idem-plan-{}", Uuid::now_v7())),
            Some(format!("req-{}", Uuid::now_v7())),
            Some(format!("corr-{}", Uuid::now_v7())),
        )
        .await
        .expect("create sales plan should succeed");

    repo.change_sales_plan_status(
        seller_id,
        sales_plan.id,
        SalesPlanStatus::Active,
        Some(format!("req-{}", Uuid::now_v7())),
        Some(format!("corr-{}", Uuid::now_v7())),
    )
    .await
    .expect("activate sales plan should succeed");

    repo.publish_listing(
        seller_id,
        listing.id,
        Some(ListingVisibility::Public),
        Some("go live".to_string()),
        Some(format!("req-{}", Uuid::now_v7())),
        Some(format!("corr-{}", Uuid::now_v7())),
    )
    .await
    .expect("publish listing should succeed");

    let active_version_id = sales_plan
        .active_version_id
        .expect("sales plan active version id should exist");

    (
        seller_id,
        asset.id,
        version.id,
        listing.id,
        sales_plan.id,
        active_version_id,
    )
}

async fn insert_pending_mock_payment(
    pool: &PgPool,
    order_id: Uuid,
    buyer_id: Uuid,
    seller_id: Uuid,
    amount: &str,
    idempotency_key: Option<&str>,
) -> Uuid {
    let payment_id = Uuid::now_v7();
    let amount_decimal = Decimal::from_str_exact(amount).expect("valid pending payment amount");
    sqlx::query(
        r#"
        INSERT INTO payments (
            id, payment_no, order_id, buyer_id, seller_id,
            provider, method, status, out_trade_no, currency,
            amount, subject, idempotency_key, expires_at, created_at, updated_at
        ) VALUES (
            $1, $2, $3, $4, $5,
            'mock', 'mock_balance', 'pending', $6, 'CNY',
            $7, 'Pending Payment', $8, NOW() + INTERVAL '20 minute', NOW(), NOW()
        )
        "#,
    )
    .bind(payment_id)
    .bind(format!("PAY{}", Uuid::now_v7().as_simple()))
    .bind(order_id)
    .bind(buyer_id)
    .bind(seller_id)
    .bind(format!("OUT{}", Uuid::now_v7().as_simple()))
    .bind(amount_decimal)
    .bind(idempotency_key)
    .execute(pool)
    .await
    .expect("insert pending payment");
    payment_id
}

#[tokio::test]
#[serial]
async fn mock_payment_success_updates_wallet_ledger_revenue_and_outbox() {
    let ctx = setup().await;
    let buyer_id = create_user(&ctx.repo, UserRole::Buyer, "pay-buyer").await;
    let (seller_id, _asset_id, _asset_version_id, listing_id, sales_plan_id, active_version_id) =
        seed_active_public_listing_and_plan(&ctx.repo, &ctx.pool, "45.000000").await;

    let order = ctx
        .service
        .create_order(
            buyer_id,
            CreateOrderRequest {
                listing_id,
                sales_plan_id,
                sales_plan_version_id: Some(active_version_id),
                quantity: Some(1),
            },
            Some(format!("idem-order-{}", Uuid::now_v7())),
            Some(format!("req-{}", Uuid::now_v7())),
            Some(format!("corr-{}", Uuid::now_v7())),
        )
        .await
        .expect("create order should succeed");

    let _precreated_payment_id =
        insert_pending_mock_payment(&ctx.pool, order.id, buyer_id, seller_id, "45.000000", None)
            .await;

    let pay_resp = ctx
        .service
        .pay_order_mock(
            order.id,
            buyer_id,
            Some(format!("idem-pay-{}", Uuid::now_v7())),
            Some(format!("req-{}", Uuid::now_v7())),
            Some(format!("corr-{}", Uuid::now_v7())),
        )
        .await
        .expect("pay should succeed");

    assert_eq!(pay_resp.status, "succeeded");

    let order_status: String = sqlx::query_scalar("SELECT status::text FROM orders WHERE id=$1")
        .bind(order.id)
        .fetch_one(&ctx.pool)
        .await
        .expect("fetch order status");
    assert_eq!(order_status, "paid");

    let payment_status: String =
        sqlx::query_scalar("SELECT status::text FROM payments WHERE id=$1")
            .bind(pay_resp.payment_id)
            .fetch_one(&ctx.pool)
            .await
            .expect("fetch payment status");
    assert_eq!(payment_status, "succeeded");

    let amount = Decimal::from_str_exact(&pay_resp.amount).expect("valid amount");
    let buyer_default = ctx
        .cfg
        .payment
        .mock
        .buyer_default_balance
        .parse::<Decimal>()
        .expect("valid buyer default");
    let seller_default = ctx
        .cfg
        .payment
        .mock
        .seller_default_balance
        .parse::<Decimal>()
        .expect("valid seller default");

    let buyer_balance: Decimal = sqlx::query_scalar(
        "SELECT available_balance FROM user_wallets WHERE user_id=$1 AND currency=$2",
    )
    .bind(buyer_id)
    .bind("CNY")
    .fetch_one(&ctx.pool)
    .await
    .expect("fetch buyer wallet");
    assert_eq!(
        buyer_balance.round_dp(6),
        (buyer_default - amount).round_dp(6)
    );

    let seller_balance: Decimal = sqlx::query_scalar(
        "SELECT available_balance FROM user_wallets WHERE user_id=$1 AND currency=$2",
    )
    .bind(seller_id)
    .bind("CNY")
    .fetch_one(&ctx.pool)
    .await
    .expect("fetch seller wallet");
    assert_eq!(
        seller_balance.round_dp(6),
        (seller_default + amount).round_dp(6)
    );

    let buyer_ledger_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(1)::bigint FROM wallet_ledger_entries WHERE payment_id=$1 AND user_id=$2 AND direction='debit'",
    )
    .bind(pay_resp.payment_id)
    .bind(buyer_id)
    .fetch_one(&ctx.pool)
    .await
    .expect("count buyer ledger entries");
    assert_eq!(buyer_ledger_count, 1);

    let seller_ledger_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(1)::bigint FROM wallet_ledger_entries WHERE payment_id=$1 AND user_id=$2 AND direction='credit' AND entry_type='income'",
    )
    .bind(pay_resp.payment_id)
    .bind(seller_id)
    .fetch_one(&ctx.pool)
    .await
    .expect("count seller ledger entries");
    assert_eq!(seller_ledger_count, 1);

    let revenue_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(1)::bigint FROM seller_revenue_records WHERE payment_id=$1",
    )
    .bind(pay_resp.payment_id)
    .fetch_one(&ctx.pool)
    .await
    .expect("count seller revenue");
    assert_eq!(revenue_count, 1);

    let order_paid_outbox_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(1)::bigint FROM outbox_events WHERE aggregate_id=$1 AND event_type='order.paid.v1'",
    )
    .bind(order.id)
    .fetch_one(&ctx.pool)
    .await
    .expect("count order.paid outbox events");
    assert_eq!(order_paid_outbox_count, 1);

    let payload_currency: String = sqlx::query_scalar(
        "SELECT payload->>'currency' FROM outbox_events WHERE aggregate_id=$1 AND event_type='order.paid.v1' ORDER BY created_at DESC LIMIT 1",
    )
    .bind(order.id)
    .fetch_one(&ctx.pool)
    .await
    .expect("query order.paid payload currency");
    assert_eq!(payload_currency, "CNY");

    let payload_payable: String = sqlx::query_scalar(
        "SELECT payload->>'payable_amount' FROM outbox_events WHERE aggregate_id=$1 AND event_type='order.paid.v1' ORDER BY created_at DESC LIMIT 1",
    )
    .bind(order.id)
    .fetch_one(&ctx.pool)
    .await
    .expect("query order.paid payload payable_amount");
    assert_eq!(payload_payable, order.payable_amount);
}

#[tokio::test]
#[serial]
async fn repeated_mock_payment_same_idempotency_key_does_not_double_charge() {
    let ctx = setup().await;
    let buyer_id = create_user(&ctx.repo, UserRole::Buyer, "idem-buyer").await;
    let (seller_id, _asset_id, _asset_version_id, listing_id, sales_plan_id, active_version_id) =
        seed_active_public_listing_and_plan(&ctx.repo, &ctx.pool, "45.000000").await;

    let order = ctx
        .service
        .create_order(
            buyer_id,
            CreateOrderRequest {
                listing_id,
                sales_plan_id,
                sales_plan_version_id: Some(active_version_id),
                quantity: Some(1),
            },
            Some(format!("idem-order-{}", Uuid::now_v7())),
            Some(format!("req-{}", Uuid::now_v7())),
            Some(format!("corr-{}", Uuid::now_v7())),
        )
        .await
        .expect("create order should succeed");

    let idem_pay = format!("idem-pay-{}", Uuid::now_v7());
    let _precreated_payment_id = insert_pending_mock_payment(
        &ctx.pool,
        order.id,
        buyer_id,
        seller_id,
        "45.000000",
        Some(idem_pay.as_str()),
    )
    .await;
    let first = ctx
        .service
        .pay_order_mock(
            order.id,
            buyer_id,
            Some(idem_pay.clone()),
            Some(format!("req-{}", Uuid::now_v7())),
            Some(format!("corr-{}", Uuid::now_v7())),
        )
        .await
        .expect("first pay should succeed");

    let buyer_balance_after_first: Decimal = sqlx::query_scalar(
        "SELECT available_balance FROM user_wallets WHERE user_id=$1 AND currency='CNY'",
    )
    .bind(buyer_id)
    .fetch_one(&ctx.pool)
    .await
    .expect("query buyer balance after first pay");

    let seller_ledger_count_after_first: i64 = sqlx::query_scalar(
        "SELECT COUNT(1)::bigint FROM wallet_ledger_entries WHERE payment_id=$1",
    )
    .bind(first.payment_id)
    .fetch_one(&ctx.pool)
    .await
    .expect("query ledger count after first pay");

    let second = ctx
        .service
        .pay_order_mock(
            order.id,
            buyer_id,
            Some(idem_pay),
            Some(format!("req-{}", Uuid::now_v7())),
            Some(format!("corr-{}", Uuid::now_v7())),
        )
        .await
        .expect("second pay should return existing result");

    assert_eq!(first.payment_id, second.payment_id);

    let buyer_balance_after_second: Decimal = sqlx::query_scalar(
        "SELECT available_balance FROM user_wallets WHERE user_id=$1 AND currency='CNY'",
    )
    .bind(buyer_id)
    .fetch_one(&ctx.pool)
    .await
    .expect("query buyer balance after second pay");
    assert_eq!(buyer_balance_after_first, buyer_balance_after_second);

    let ledger_count_after_second: i64 = sqlx::query_scalar(
        "SELECT COUNT(1)::bigint FROM wallet_ledger_entries WHERE payment_id=$1",
    )
    .bind(first.payment_id)
    .fetch_one(&ctx.pool)
    .await
    .expect("query ledger count after second pay");
    assert_eq!(seller_ledger_count_after_first, ledger_count_after_second);

    let order_paid_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(1)::bigint FROM outbox_events WHERE aggregate_id=$1 AND event_type='order.paid.v1'",
    )
    .bind(order.id)
    .fetch_one(&ctx.pool)
    .await
    .expect("count order.paid outbox events");
    assert_eq!(order_paid_count, 1);
}

#[tokio::test]
#[serial]
async fn insufficient_balance_returns_error_and_marks_payment_failed() {
    let ctx = setup().await;
    let buyer_id = create_user(&ctx.repo, UserRole::Buyer, "insufficient-buyer").await;
    let (seller_id, _asset_id, _asset_version_id, listing_id, sales_plan_id, active_version_id) =
        seed_active_public_listing_and_plan(&ctx.repo, &ctx.pool, "99.999999").await;

    sqlx::query(
        r#"
        INSERT INTO user_wallets (
            id, user_id, currency, available_balance, frozen_balance,
            total_income, total_expense, version, created_at, updated_at
        ) VALUES ($1, $2, 'CNY', 0, 0, 0, 0, 0, NOW(), NOW())
        ON CONFLICT (user_id, currency)
        DO UPDATE SET available_balance=0, updated_at=NOW()
        "#,
    )
    .bind(Uuid::now_v7())
    .bind(buyer_id)
    .execute(&ctx.pool)
    .await
    .expect("set buyer wallet balance to zero");

    let order = ctx
        .service
        .create_order(
            buyer_id,
            CreateOrderRequest {
                listing_id,
                sales_plan_id,
                sales_plan_version_id: Some(active_version_id),
                quantity: Some(1),
            },
            Some(format!("idem-order-{}", Uuid::now_v7())),
            Some(format!("req-{}", Uuid::now_v7())),
            Some(format!("corr-{}", Uuid::now_v7())),
        )
        .await
        .expect("create order should succeed");

    let idem_pay = format!("idem-pay-{}", Uuid::now_v7());
    let _precreated_payment_id = insert_pending_mock_payment(
        &ctx.pool,
        order.id,
        buyer_id,
        seller_id,
        "99.999999",
        Some(idem_pay.as_str()),
    )
    .await;

    let err = ctx
        .service
        .pay_order_mock(
            order.id,
            buyer_id,
            Some(idem_pay),
            Some(format!("req-{}", Uuid::now_v7())),
            Some(format!("corr-{}", Uuid::now_v7())),
        )
        .await
        .expect_err("pay should fail for insufficient balance");

    assert!(
        matches!(err, AppPaymentError::InsufficientBalance),
        "expected InsufficientBalance, got: {err:?}"
    );

    let order_status: String = sqlx::query_scalar("SELECT status::text FROM orders WHERE id=$1")
        .bind(order.id)
        .fetch_one(&ctx.pool)
        .await
        .expect("query order status");
    assert_eq!(order_status, "payment_failed");

    let payment_failed_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(1)::bigint FROM payments WHERE order_id=$1 AND status='failed'",
    )
    .bind(order.id)
    .fetch_one(&ctx.pool)
    .await
    .expect("query failed payments");
    assert_eq!(payment_failed_count, 1);
}

#[tokio::test]
#[serial]
async fn payment_rejects_when_order_payable_amount_mismatches_price_snapshot() {
    let ctx = setup().await;
    let buyer_id = create_user(&ctx.repo, UserRole::Buyer, "mismatch-buyer").await;
    let (_seller_id, _asset_id, _asset_version_id, listing_id, sales_plan_id, active_version_id) =
        seed_active_public_listing_and_plan(&ctx.repo, &ctx.pool, "20.000000").await;

    let order = ctx
        .service
        .create_order(
            buyer_id,
            CreateOrderRequest {
                listing_id,
                sales_plan_id,
                sales_plan_version_id: Some(active_version_id),
                quantity: Some(1),
            },
            Some(format!("idem-order-{}", Uuid::now_v7())),
            Some(format!("req-{}", Uuid::now_v7())),
            Some(format!("corr-{}", Uuid::now_v7())),
        )
        .await
        .expect("create order should succeed");

    sqlx::query(
        "UPDATE orders SET payable_amount = payable_amount + 1, updated_at=NOW() WHERE id=$1",
    )
    .bind(order.id)
    .execute(&ctx.pool)
    .await
    .expect("tamper payable amount");

    let err = ctx
        .service
        .pay_order_mock(
            order.id,
            buyer_id,
            Some(format!("idem-pay-{}", Uuid::now_v7())),
            Some(format!("req-{}", Uuid::now_v7())),
            Some(format!("corr-{}", Uuid::now_v7())),
        )
        .await
        .expect_err("payment should be rejected");

    assert!(matches!(err, AppPaymentError::Unprocessable(_)));

    let payment_count: i64 =
        sqlx::query_scalar("SELECT COUNT(1)::bigint FROM payments WHERE order_id=$1")
            .bind(order.id)
            .fetch_one(&ctx.pool)
            .await
            .expect("query payment count");
    assert_eq!(payment_count, 0);

    if ctx.service.config.enable_audit_log {
        let audit_mismatch_count: i64 = sqlx::query_scalar(
            "SELECT COUNT(1)::bigint FROM audit_logs WHERE action='payment.amount_mismatch' AND resource_id=$1",
        )
        .bind(order.id)
        .fetch_one(&ctx.pool)
        .await
        .expect("query mismatch audit count");
        assert_eq!(audit_mismatch_count, 1);
    }
}

#[tokio::test]
#[serial]
async fn order_timeout_worker_expires_order_and_closes_created_payment() {
    let ctx = setup().await;
    let buyer_id = create_user(&ctx.repo, UserRole::Buyer, "timeout-buyer").await;
    let seller_id = create_user(&ctx.repo, UserRole::Seller, "timeout-seller").await;
    let (_seller_seed, _asset_id, _asset_version_id, listing_id, sales_plan_id, active_version_id) =
        seed_active_public_listing_and_plan(&ctx.repo, &ctx.pool, "30.000000").await;

    let order = ctx
        .service
        .create_order(
            buyer_id,
            CreateOrderRequest {
                listing_id,
                sales_plan_id,
                sales_plan_version_id: Some(active_version_id),
                quantity: Some(1),
            },
            Some(format!("idem-order-{}", Uuid::now_v7())),
            Some(format!("req-{}", Uuid::now_v7())),
            Some(format!("corr-{}", Uuid::now_v7())),
        )
        .await
        .expect("create order should succeed");

    sqlx::query(
        "UPDATE orders SET expires_at = NOW() - INTERVAL '1 minute', updated_at=NOW() WHERE id=$1",
    )
    .bind(order.id)
    .execute(&ctx.pool)
    .await
    .expect("force order expired");

    let payment_id = Uuid::now_v7();
    sqlx::query(
        r#"
        INSERT INTO payments (
            id, payment_no, order_id, buyer_id, seller_id,
            provider, method, status, out_trade_no, currency,
            amount, subject, expires_at, created_at, updated_at
        ) VALUES (
            $1, $2, $3, $4, $5,
            'mock', 'mock_balance', 'created', $6, 'CNY',
            30.000000, 'Timeout Payment', NOW() + INTERVAL '10 minute', NOW(), NOW()
        )
        "#,
    )
    .bind(payment_id)
    .bind(format!("PAY{}", Uuid::now_v7().as_simple()))
    .bind(order.id)
    .bind(buyer_id)
    .bind(seller_id)
    .bind(format!("OUT{}", Uuid::now_v7().as_simple()))
    .execute(&ctx.pool)
    .await
    .expect("insert created payment");

    let mut order_status = String::new();
    for _ in 0..5 {
        let _ = ctx
            .service
            .process_order_timeout_once(1000)
            .await
            .expect("timeout worker should run");
        order_status = sqlx::query_scalar("SELECT status::text FROM orders WHERE id=$1")
            .bind(order.id)
            .fetch_one(&ctx.pool)
            .await
            .expect("query order status");
        if order_status == "expired" {
            break;
        }
    }
    assert_eq!(order_status, "expired");

    let payment_status: String =
        sqlx::query_scalar("SELECT status::text FROM payments WHERE id=$1")
            .bind(payment_id)
            .fetch_one(&ctx.pool)
            .await
            .expect("query payment status");
    assert_eq!(payment_status, "closed");
}

#[tokio::test]
#[serial]
async fn order_timeout_worker_skips_non_expired_orders() {
    let ctx = setup().await;
    let buyer_id = create_user(&ctx.repo, UserRole::Buyer, "timeout-not-expired-buyer").await;
    let (_seller_id, _asset_id, _asset_version_id, listing_id, sales_plan_id, active_version_id) =
        seed_active_public_listing_and_plan(&ctx.repo, &ctx.pool, "31.000000").await;

    let order = ctx
        .service
        .create_order(
            buyer_id,
            CreateOrderRequest {
                listing_id,
                sales_plan_id,
                sales_plan_version_id: Some(active_version_id),
                quantity: Some(1),
            },
            Some(format!("idem-order-{}", Uuid::now_v7())),
            Some(format!("req-{}", Uuid::now_v7())),
            Some(format!("corr-{}", Uuid::now_v7())),
        )
        .await
        .expect("create order should succeed");

    let _ = ctx
        .service
        .process_order_timeout_once(1000)
        .await
        .expect("timeout worker should run");

    let order_status: String = sqlx::query_scalar("SELECT status::text FROM orders WHERE id=$1")
        .bind(order.id)
        .fetch_one(&ctx.pool)
        .await
        .expect("query order status");
    assert_eq!(order_status, "pending_payment");
}

#[tokio::test]
#[serial]
async fn payment_succeeded_event_uses_actual_from_status() {
    let ctx = setup().await;
    let buyer_id = create_user(&ctx.repo, UserRole::Buyer, "from-status-buyer").await;
    let (seller_id, _asset_id, _asset_version_id, listing_id, sales_plan_id, active_version_id) =
        seed_active_public_listing_and_plan(&ctx.repo, &ctx.pool, "66.600000").await;

    let order = ctx
        .service
        .create_order(
            buyer_id,
            CreateOrderRequest {
                listing_id,
                sales_plan_id,
                sales_plan_version_id: Some(active_version_id),
                quantity: Some(1),
            },
            Some(format!("idem-order-{}", Uuid::now_v7())),
            Some(format!("req-{}", Uuid::now_v7())),
            Some(format!("corr-{}", Uuid::now_v7())),
        )
        .await
        .expect("create order should succeed");

    let pending_payment_id = Uuid::now_v7();
    sqlx::query(
        r#"
        INSERT INTO payments (
            id, payment_no, order_id, buyer_id, seller_id,
            provider, method, status, out_trade_no, currency,
            amount, subject, idempotency_key, expires_at, created_at, updated_at
        ) VALUES (
            $1, $2, $3, $4, $5,
            'mock', 'mock_balance', 'pending', $6, 'CNY',
            66.600000, 'Pending Payment', $7, NOW() + INTERVAL '20 minute', NOW(), NOW()
        )
        "#,
    )
    .bind(pending_payment_id)
    .bind(format!("PAY{}", Uuid::now_v7().as_simple()))
    .bind(order.id)
    .bind(buyer_id)
    .bind(seller_id)
    .bind(format!("OUT{}", Uuid::now_v7().as_simple()))
    .bind(format!("idem-existing-{}", Uuid::now_v7()))
    .execute(&ctx.pool)
    .await
    .expect("insert pending payment");

    let resp = ctx
        .service
        .pay_order_mock(
            order.id,
            buyer_id,
            Some(format!("idem-pay-{}", Uuid::now_v7())),
            Some(format!("req-{}", Uuid::now_v7())),
            Some(format!("corr-{}", Uuid::now_v7())),
        )
        .await
        .expect("pay should succeed");

    let from_status: String = sqlx::query_scalar(
        "SELECT from_status::text FROM payment_events WHERE payment_id=$1 AND event_type='payment_succeeded' ORDER BY created_at DESC LIMIT 1",
    )
    .bind(resp.payment_id)
    .fetch_one(&ctx.pool)
    .await
    .expect("query payment_succeeded from_status");
    assert_eq!(from_status, "pending");
}

#[tokio::test]
#[serial]
async fn concurrent_payment_requests_do_not_double_debit() {
    let ctx = setup().await;
    let buyer_id = create_user(&ctx.repo, UserRole::Buyer, "concurrency-buyer").await;
    let (_seller_id, _asset_id, _asset_version_id, listing_id, sales_plan_id, active_version_id) =
        seed_active_public_listing_and_plan(&ctx.repo, &ctx.pool, "45.000000").await;

    let order = ctx
        .service
        .create_order(
            buyer_id,
            CreateOrderRequest {
                listing_id,
                sales_plan_id,
                sales_plan_version_id: Some(active_version_id),
                quantity: Some(1),
            },
            Some(format!("idem-order-{}", Uuid::now_v7())),
            Some(format!("req-{}", Uuid::now_v7())),
            Some(format!("corr-{}", Uuid::now_v7())),
        )
        .await
        .expect("create order should succeed");

    let svc_a = ctx.service.clone();
    let svc_b = ctx.service.clone();
    let order_id = order.id;

    let t1 = tokio::spawn(async move {
        svc_a
            .pay_order_mock(
                order_id,
                buyer_id,
                Some(format!("idem-a-{}", Uuid::now_v7())),
                Some(format!("req-{}", Uuid::now_v7())),
                Some(format!("corr-{}", Uuid::now_v7())),
            )
            .await
    });
    let t2 = tokio::spawn(async move {
        svc_b
            .pay_order_mock(
                order_id,
                buyer_id,
                Some(format!("idem-b-{}", Uuid::now_v7())),
                Some(format!("req-{}", Uuid::now_v7())),
                Some(format!("corr-{}", Uuid::now_v7())),
            )
            .await
    });

    let r1 = t1.await.expect("task1 join");
    let r2 = t2.await.expect("task2 join");

    let success_count = [r1.as_ref(), r2.as_ref()]
        .iter()
        .filter(|r| r.is_ok())
        .count();
    assert_eq!(success_count, 1);

    let conflict_count = [r1.as_ref(), r2.as_ref()]
        .iter()
        .filter(|r| matches!(r, Err(AppPaymentError::Conflict(_))))
        .count();
    let internal_count = [r1.as_ref(), r2.as_ref()]
        .iter()
        .filter(|r| matches!(r, Err(AppPaymentError::Internal)))
        .count();
    assert!(
        conflict_count + internal_count >= 1,
        "expected at least one non-success concurrent result, got r1={r1:?}, r2={r2:?}"
    );

    let buyer_ledger_debit_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(1)::bigint FROM wallet_ledger_entries WHERE order_id=$1 AND direction='debit'",
    )
    .bind(order.id)
    .fetch_one(&ctx.pool)
    .await
    .expect("count buyer debit ledger entries");
    assert_eq!(buyer_ledger_debit_count, 1);
}

#[tokio::test]
#[serial]
async fn concurrent_get_wallet_me_creates_single_wallet_and_audit_once() {
    let ctx = setup().await;
    let buyer_id = create_user(&ctx.repo, UserRole::Buyer, "wallet-race-buyer").await;

    sqlx::query("DELETE FROM user_wallets WHERE user_id=$1 AND currency='CNY'")
        .bind(buyer_id)
        .execute(&ctx.pool)
        .await
        .expect("cleanup auto-initialized wallet");
    sqlx::query("DELETE FROM audit_logs WHERE action='wallet.created' AND payload->>'user_id'=$1")
        .bind(buyer_id.to_string())
        .execute(&ctx.pool)
        .await
        .expect("cleanup wallet.created audit logs for test user");

    let svc_a = ctx.service.clone();
    let svc_b = ctx.service.clone();

    let t1 = tokio::spawn(async move { svc_a.get_wallet_me(buyer_id).await });
    let t2 = tokio::spawn(async move { svc_b.get_wallet_me(buyer_id).await });

    let r1 = t1.await.expect("task1 join").expect("task1 wallet");
    let r2 = t2.await.expect("task2 join").expect("task2 wallet");
    assert_eq!(r1.id, r2.id);

    let wallet_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(1)::bigint FROM user_wallets WHERE user_id=$1 AND currency='CNY'",
    )
    .bind(buyer_id)
    .fetch_one(&ctx.pool)
    .await
    .expect("count wallets");
    assert_eq!(wallet_count, 1);

    let wallet_created_audit_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(1)::bigint FROM audit_logs WHERE action='wallet.created' AND payload->>'user_id'=$1",
    )
    .bind(buyer_id.to_string())
    .fetch_one(&ctx.pool)
    .await
    .expect("count wallet.created audit logs");
    assert_eq!(wallet_created_audit_count, 1);
}

#[tokio::test]
#[serial]
async fn reconcile_payment_admin_rejects_non_admin_actor() {
    let ctx = setup().await;
    let buyer_id = create_user(&ctx.repo, UserRole::Buyer, "reconcile-role-buyer").await;
    let (seller_id, _asset_id, _asset_version_id, listing_id, sales_plan_id, active_version_id) =
        seed_active_public_listing_and_plan(&ctx.repo, &ctx.pool, "12.340000").await;

    let order = ctx
        .service
        .create_order(
            buyer_id,
            CreateOrderRequest {
                listing_id,
                sales_plan_id,
                sales_plan_version_id: Some(active_version_id),
                quantity: Some(1),
            },
            Some(format!("idem-order-{}", Uuid::now_v7())),
            Some(format!("req-{}", Uuid::now_v7())),
            Some(format!("corr-{}", Uuid::now_v7())),
        )
        .await
        .expect("create order should succeed");

    let payment_id = insert_pending_mock_payment(
        &ctx.pool,
        order.id,
        buyer_id,
        seller_id,
        "12.340000",
        Some(format!("idem-pay-{}", Uuid::now_v7()).as_str()),
    )
    .await;

    let err = ctx
        .service
        .reconcile_payment_admin(payment_id, buyer_id, None, None)
        .await
        .expect_err("buyer actor must not pass admin reconcile");
    assert!(matches!(err, AppPaymentError::Forbidden));
}

#[tokio::test]
#[serial]
async fn reconcile_payment_for_buyer_rejects_other_buyer_payment() {
    let ctx = setup().await;
    let buyer_a = create_user(&ctx.repo, UserRole::Buyer, "reconcile-buyer-a").await;
    let buyer_b = create_user(&ctx.repo, UserRole::Buyer, "reconcile-buyer-b").await;
    let (seller_id, _asset_id, _asset_version_id, listing_id, sales_plan_id, active_version_id) =
        seed_active_public_listing_and_plan(&ctx.repo, &ctx.pool, "23.450000").await;

    let order = ctx
        .service
        .create_order(
            buyer_a,
            CreateOrderRequest {
                listing_id,
                sales_plan_id,
                sales_plan_version_id: Some(active_version_id),
                quantity: Some(1),
            },
            Some(format!("idem-order-{}", Uuid::now_v7())),
            Some(format!("req-{}", Uuid::now_v7())),
            Some(format!("corr-{}", Uuid::now_v7())),
        )
        .await
        .expect("create order should succeed");

    let payment_id = insert_pending_mock_payment(
        &ctx.pool,
        order.id,
        buyer_a,
        seller_id,
        "23.450000",
        Some(format!("idem-pay-{}", Uuid::now_v7()).as_str()),
    )
    .await;

    let err = ctx
        .service
        .reconcile_payment_for_buyer(payment_id, buyer_b, None, None)
        .await
        .expect_err("other buyer should be forbidden");
    assert!(matches!(err, AppPaymentError::Forbidden));
}
