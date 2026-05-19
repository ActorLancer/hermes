use app_assets::{
    AppAssetError, AssetRepository, BillingModel, ChangeRequirementItem, CreateListingRequest,
    CreateSalesPlanRequest, DeliveryMode, LicenseScope, ListingStatus, ListingVisibility,
    NewAssetInput, NewAssetVersionInput, RestoreListingRequest, SalesPlanStatus,
    UpdateSalesPlanRequest,
};
use app_auth::{
    AuthAuditRepository, AuthRequestContext, AuthWorkflowTxRepository, CreateEmailCodeInput,
    CredentialRepository, EmailCodePurpose, EmailCodeRepository, NewUserRecord,
    RefreshTokenRepository, RegisterTxInput, UserRepository,
};
use infra_config::AppConfig;
use infra_db::connect_database;
use rust_decimal::Decimal;
use sqlx::Row;
use time::OffsetDateTime;
use uuid::Uuid;

use crate::WalletInitSettings;
use crate::repos::asset::{
    build_change_requirements_payload, derive_change_decision_reason, validate_listing_transition,
    validate_sales_plan_transition,
};
use crate::repos::common::errors::map_asset_error_message;
use crate::repos::repository::SqlxAuthRepositories;

async fn setup() -> (SqlxAuthRepositories, sqlx::PgPool) {
    let cfg = AppConfig::load().expect("config");
    let db = connect_database(&cfg.database)
        .await
        .expect("db connect should succeed");
    let pool = db.sqlx.expect("sqlx pool should be enabled");
    (SqlxAuthRepositories::new(pool.clone()), pool)
}

fn ctx() -> AuthRequestContext {
    AuthRequestContext {
        ip_address: Some("127.0.0.1".to_string()),
        user_agent: Some("repo-tests".to_string()),
        request_id: Some("req-test".to_string()),
    }
}

fn uniq(label: &str) -> String {
    format!("{label}-{}", Uuid::now_v7())
}

async fn insert_register_email_code(pool: &sqlx::PgPool, email_normalized: &str, code_hash: &str) {
    sqlx::query(
        r#"
        INSERT INTO email_verification_codes (
            id, purpose, user_id, email_normalized, email_masked, code_hash,
            challenge_id, attempts, max_attempts, expires_at, consumed_at,
            request_ip, user_agent, request_id, created_at
        )
        VALUES (
            $1, 'register', NULL, $2, 'm***@example.com', $3,
            NULL, 0, 5, NOW() + INTERVAL '30 minute', NULL,
            NULL, NULL, NULL, NOW()
        )
        "#,
    )
    .bind(Uuid::now_v7())
    .bind(email_normalized)
    .bind(code_hash)
    .execute(pool)
    .await
    .expect("insert register email code");
}

async fn seed_pending_review_case(
    repo: &SqlxAuthRepositories,
    pool: &sqlx::PgPool,
) -> (Uuid, Uuid, Uuid, Uuid, Uuid) {
    let seller_email = format!("{}@example.com", uniq("review-seller"));
    let seller = repo
        .create_user(app_auth::NewUserRecord {
            username: uniq("review-seller"),
            email: seller_email.clone(),
            email_normalized: seller_email,
            display_name: "Review Seller".to_string(),
            role: domain_user::UserRole::Seller,
            email_verified_at: OffsetDateTime::now_utc(),
        })
        .await
        .expect("create seller should succeed");
    let admin_email = format!("{}@example.com", uniq("review-admin"));
    let admin = repo
        .create_user(app_auth::NewUserRecord {
            username: uniq("review-admin"),
            email: admin_email.clone(),
            email_normalized: admin_email,
            display_name: "Review Admin".to_string(),
            role: domain_user::UserRole::Admin,
            email_verified_at: OffsetDateTime::now_utc(),
        })
        .await
        .expect("create admin should succeed");

    let asset = repo
        .create_asset(NewAssetInput {
            owner_user_id: seller.id,
            title: "Review Target".to_string(),
            slug: uniq("review-target"),
            description: Some("asset for review lifecycle tests".to_string()),
            category: Some("finance".to_string()),
            tags: vec!["test".to_string()],
        })
        .await
        .expect("create asset should succeed");
    let version = repo
        .create_version(NewAssetVersionInput {
            asset_id: asset.id,
            created_by: seller.id,
            version_label: Some("v1".to_string()),
        })
        .await
        .expect("create version should succeed");

    let review_request_id = Uuid::now_v7();
    let request_hash = format!("hash-{}", Uuid::now_v7());
    sqlx::query(
        r#"
        INSERT INTO asset_review_requests (
            id, asset_id, asset_version_id, seller_id, review_round, status, submitted_by,
            submitted_at, asset_snapshot, request_hash, created_at, updated_at
        )
        VALUES (
            $1, $2, $3, $4, 1, 'pending_review', $4,
            NOW(), '{}'::jsonb, $5, NOW(), NOW()
        )
        "#,
    )
    .bind(review_request_id)
    .bind(asset.id)
    .bind(version.id)
    .bind(seller.id)
    .bind(request_hash)
    .execute(pool)
    .await
    .expect("insert pending review request");

    sqlx::query(
        r#"
        UPDATE data_assets
        SET status='pending_review',
            review_status='pending_review',
            current_version_id=$2,
            current_review_request_id=$3,
            submitted_for_review_at=NOW(),
            review_version=review_version + 1,
            updated_at=NOW()
        WHERE id=$1
        "#,
    )
    .bind(asset.id)
    .bind(version.id)
    .bind(review_request_id)
    .execute(pool)
    .await
    .expect("update asset to pending review");
    sqlx::query(
        "UPDATE data_asset_versions SET status='pending_review', updated_at=NOW() WHERE id=$1",
    )
    .bind(version.id)
    .execute(pool)
    .await
    .expect("update version to pending review");

    (seller.id, admin.id, asset.id, version.id, review_request_id)
}

async fn create_user_with_role(
    repo: &SqlxAuthRepositories,
    role: domain_user::UserRole,
    label: &str,
) -> Uuid {
    let email = format!("{}@example.com", uniq(label));
    repo.create_user(app_auth::NewUserRecord {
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

async fn seed_approved_asset_version(
    repo: &SqlxAuthRepositories,
    pool: &sqlx::PgPool,
) -> (Uuid, Uuid, Uuid) {
    let seller_id = create_user_with_role(repo, domain_user::UserRole::Seller, "mk-seller").await;
    let asset = repo
        .create_asset(NewAssetInput {
            owner_user_id: seller_id,
            title: "Market Asset".to_string(),
            slug: uniq("market-asset"),
            description: Some("asset for marketplace tests".to_string()),
            category: Some("finance".to_string()),
            tags: vec!["marketplace".to_string()],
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
        SET status='approved',
            review_status='approved',
            current_version_id=$2,
            approved_at=NOW(),
            updated_at=NOW()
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
            schema_fingerprint='metadata-hash-v1',
            row_count=1000,
            table_count=20,
            updated_at=NOW()
        WHERE id=$1
        "#,
    )
    .bind(version.id)
    .execute(pool)
    .await
    .expect("update version approved");

    (seller_id, asset.id, version.id)
}

async fn create_listing_for_approved_asset(
    repo: &SqlxAuthRepositories,
    seller_id: Uuid,
    asset_id: Uuid,
    version_id: Uuid,
    slug: &str,
) -> app_assets::ListingSummary {
    repo.create_listing(
        seller_id,
        CreateListingRequest {
            asset_id,
            asset_version_id: version_id,
            title: "Listing Title".to_string(),
            slug: slug.to_string(),
            summary: "Listing Summary".to_string(),
            description: Some("Listing Description".to_string()),
            visibility: ListingVisibility::Private,
            category_id: None,
            tags: vec!["tag1".to_string()],
            cover_object_key: None,
        },
        Some(format!("idem-listing-{slug}")),
        Some(format!("req-{}", Uuid::now_v7())),
        Some(format!("corr-{}", Uuid::now_v7())),
    )
    .await
    .expect("create listing should succeed")
}

#[tokio::test]
async fn create_user_and_credential() {
    let (repo, _) = setup().await;
    let username = uniq("alice");
    let email = format!("{}@example.com", uniq("alice"));
    let user = repo
        .create_user(app_auth::NewUserRecord {
            username,
            email: email.clone(),
            email_normalized: email,
            display_name: "Alice".to_string(),
            role: domain_user::UserRole::Buyer,
            email_verified_at: OffsetDateTime::now_utc(),
        })
        .await
        .expect("create user should succeed");

    repo.upsert_password_hash(user.id, "hash-v1")
        .await
        .expect("upsert credential should succeed");
    let found = repo
        .get_password_hash(user.id)
        .await
        .expect("get credential should succeed");
    assert_eq!(found.as_deref(), Some("hash-v1"));
}

#[tokio::test]
async fn register_tx_creates_wallet_with_injected_settings() {
    let (_repo, pool) = setup().await;
    let repo = SqlxAuthRepositories::new(pool.clone()).with_wallet_init(WalletInitSettings {
        create_wallet_on_register: true,
        currency: "CNY".to_string(),
        buyer_default_balance: Decimal::from_str_exact("4321.000000").expect("valid buyer balance"),
        seller_default_balance: Decimal::from_str_exact("0.000000").expect("valid seller balance"),
        admin_default_balance: Decimal::from_str_exact("0.000000").expect("valid admin balance"),
    });

    let email = format!("{}@example.com", uniq("register-wallet"));
    let code_hash = format!("code-hash-{}", Uuid::now_v7());
    insert_register_email_code(&pool, &email, &code_hash).await;

    let user = repo
        .register_tx(RegisterTxInput {
            new_user: NewUserRecord {
                username: uniq("register-wallet-user"),
                email: email.clone(),
                email_normalized: email.clone(),
                display_name: "Register Wallet".to_string(),
                role: domain_user::UserRole::Buyer,
                email_verified_at: OffsetDateTime::now_utc(),
            },
            password_hash: "argon2-hash-placeholder".to_string(),
            email_code_hash: code_hash,
            context: ctx(),
        })
        .await
        .expect("register tx should succeed");

    let wallet_balance: Decimal = sqlx::query_scalar(
        "SELECT available_balance FROM user_wallets WHERE user_id=$1 AND currency='CNY'",
    )
    .bind(user.id)
    .fetch_one(&pool)
    .await
    .expect("wallet should be created");
    assert_eq!(
        wallet_balance,
        Decimal::from_str_exact("4321.000000").expect("valid decimal")
    );
}

#[tokio::test]
async fn register_tx_respects_disable_wallet_creation_setting() {
    let (_repo, pool) = setup().await;
    let repo = SqlxAuthRepositories::new(pool.clone()).with_wallet_init(WalletInitSettings {
        create_wallet_on_register: false,
        currency: "CNY".to_string(),
        buyer_default_balance: Decimal::from_str_exact("1234.000000").expect("valid buyer balance"),
        seller_default_balance: Decimal::from_str_exact("0.000000").expect("valid seller balance"),
        admin_default_balance: Decimal::from_str_exact("0.000000").expect("valid admin balance"),
    });

    let email = format!("{}@example.com", uniq("register-no-wallet"));
    let code_hash = format!("code-hash-{}", Uuid::now_v7());
    insert_register_email_code(&pool, &email, &code_hash).await;

    let user = repo
        .register_tx(RegisterTxInput {
            new_user: NewUserRecord {
                username: uniq("register-no-wallet-user"),
                email: email.clone(),
                email_normalized: email.clone(),
                display_name: "Register No Wallet".to_string(),
                role: domain_user::UserRole::Buyer,
                email_verified_at: OffsetDateTime::now_utc(),
            },
            password_hash: "argon2-hash-placeholder".to_string(),
            email_code_hash: code_hash,
            context: ctx(),
        })
        .await
        .expect("register tx should succeed");

    let wallet_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(1)::bigint FROM user_wallets WHERE user_id=$1 AND currency='CNY'",
    )
    .bind(user.id)
    .fetch_one(&pool)
    .await
    .expect("wallet count query should succeed");
    assert_eq!(wallet_count, 0);
}

#[tokio::test]
async fn exists_checks_return_true_for_existing_user() {
    let (repo, _) = setup().await;
    let username = uniq("exists-user");
    let email = format!("{}@example.com", uniq("exists-email"));
    let normalized = email.clone();
    repo.create_user(app_auth::NewUserRecord {
        username: username.clone(),
        email,
        email_normalized: normalized.clone(),
        display_name: "Exists User".to_string(),
        role: domain_user::UserRole::Buyer,
        email_verified_at: OffsetDateTime::now_utc(),
    })
    .await
    .expect("create user should succeed");

    let username_exists = repo
        .exists_username(&username)
        .await
        .expect("exists username should succeed");
    let email_exists = repo
        .exists_email_normalized(&normalized)
        .await
        .expect("exists email should succeed");

    assert!(username_exists);
    assert!(email_exists);
}

#[tokio::test]
async fn email_code_consume_flow() {
    let (repo, _) = setup().await;
    let email = format!("{}@example.com", uniq("bob2"));
    let code_hash = uniq("hash-code");
    repo.create_email_code(CreateEmailCodeInput {
        purpose: EmailCodePurpose::Register,
        user_id: None,
        email_normalized: email.clone(),
        email_masked: "b***@example.com".to_string(),
        code_hash: code_hash.clone(),
        challenge_id: None,
        max_attempts: 5,
        expires_at: OffsetDateTime::now_utc() + time::Duration::minutes(5),
        context: ctx(),
    })
    .await
    .expect("create email code should succeed");

    repo.verify_and_consume_email_code(EmailCodePurpose::Register, &email, None, &code_hash)
        .await
        .expect("consume email code should succeed");

    let second = repo
        .verify_and_consume_email_code(EmailCodePurpose::Register, &email, None, &code_hash)
        .await;
    assert!(matches!(
        second,
        Err(app_auth::AppAuthError::InvalidEmailCode)
    ));
}

#[tokio::test]
async fn refresh_token_rotation_flow() {
    let (repo, _) = setup().await;
    let username = uniq("charlie");
    let email = format!("{}@example.com", uniq("charlie"));
    let user = repo
        .create_user(app_auth::NewUserRecord {
            username,
            email: email.clone(),
            email_normalized: email,
            display_name: "Charlie".to_string(),
            role: domain_user::UserRole::Buyer,
            email_verified_at: OffsetDateTime::now_utc(),
        })
        .await
        .expect("create user should succeed");

    let old_hash = uniq("old-hash");
    let new_hash = uniq("new-hash");
    let old = repo
        .create_refresh_token(
            user.id,
            uuid::Uuid::now_v7(),
            &old_hash,
            &ctx(),
            OffsetDateTime::now_utc() + time::Duration::hours(1),
        )
        .await
        .expect("create old refresh should succeed");

    let new_token = repo
        .create_refresh_token(
            user.id,
            old.session_id,
            &new_hash,
            &ctx(),
            OffsetDateTime::now_utc() + time::Duration::hours(1),
        )
        .await
        .expect("create new refresh should succeed");
    repo.revoke_refresh_token(old.id, "rotated", Some(new_token.id))
        .await
        .expect("revoke old refresh should succeed");

    let old_found = repo
        .find_by_token_hash(&old_hash)
        .await
        .expect("find old hash should succeed")
        .expect("old hash should exist");
    assert!(old_found.revoked_at.is_some());
}

#[tokio::test]
async fn auth_audit_insert_and_query() {
    let (repo, _) = setup().await;
    let username = uniq("dora");
    let email = format!("{}@example.com", uniq("dora"));
    let user = repo
        .create_user(app_auth::NewUserRecord {
            username,
            email: email.clone(),
            email_normalized: email,
            display_name: "Dora".to_string(),
            role: domain_user::UserRole::Admin,
            email_verified_at: OffsetDateTime::now_utc(),
        })
        .await
        .expect("create user should succeed");

    repo.append_event(
        Some(user.id),
        "login_succeeded",
        true,
        &ctx(),
        None,
        None,
        Some(serde_json::json!({"k":"v"})),
    )
    .await
    .expect("append audit should succeed");

    let mine = repo
        .list_for_user(user.id, 10)
        .await
        .expect("list mine should succeed");
    assert_eq!(mine.len(), 1);
    assert_eq!(mine[0].event_type, "login_succeeded");

    let all = repo.list_all(10).await.expect("list all should succeed");
    assert!(!all.is_empty());
}

#[test]
fn map_asset_error_message_maps_single_upload_unique_constraint() {
    let err = map_asset_error_message(
        "duplicate key value violates unique constraint \"uq_data_asset_files_asset_version\" (SQLSTATE 23505)",
    );
    assert!(matches!(
        err,
        AppAssetError::Conflict(ref msg)
        if msg == "upload already exists for this asset version"
    ));
}

#[test]
fn map_asset_error_message_maps_slug_conflict() {
    let err = map_asset_error_message(
        "duplicate key value violates unique constraint \"data_assets_slug_key\" (SQLSTATE 23505)",
    );
    assert!(matches!(
        err,
        AppAssetError::Conflict(ref msg) if msg == "slug already exists"
    ));
}

#[test]
fn build_change_requirements_payload_keeps_structured_requirements_and_reason() {
    let payload = build_change_requirements_payload(
        Some("summary".to_string()),
        &[ChangeRequirementItem {
            field: "metadata.description".to_string(),
            message: "provide data source details".to_string(),
        }],
    );
    assert_eq!(payload["reason"], "summary");
    assert_eq!(payload["requirements"][0]["field"], "metadata.description");
    assert_eq!(
        payload["requirements"][0]["message"],
        "provide data source details"
    );
}

#[test]
fn derive_change_decision_reason_falls_back_when_reason_missing() {
    let reason = derive_change_decision_reason(None, Some("add required fields".to_string()));
    assert_eq!(reason, "add required fields");
    let default_reason = derive_change_decision_reason(None, None);
    assert_eq!(default_reason, "See change requirements");
}

#[tokio::test]
async fn suspend_asset_writes_business_audit_log_and_not_auth_audit_log() {
    let (repo, pool) = setup().await;

    let reviewer_email = format!("{}@example.com", uniq("suspend-reviewer"));
    let reviewer = repo
        .create_user(app_auth::NewUserRecord {
            username: uniq("suspend-reviewer"),
            email: reviewer_email.clone(),
            email_normalized: reviewer_email,
            display_name: "Suspend Reviewer".to_string(),
            role: domain_user::UserRole::Admin,
            email_verified_at: OffsetDateTime::now_utc(),
        })
        .await
        .expect("create reviewer user should succeed");

    let owner_email = format!("{}@example.com", uniq("suspend-owner"));
    let owner = repo
        .create_user(app_auth::NewUserRecord {
            username: uniq("suspend-owner"),
            email: owner_email.clone(),
            email_normalized: owner_email,
            display_name: "Suspend Owner".to_string(),
            role: domain_user::UserRole::Seller,
            email_verified_at: OffsetDateTime::now_utc(),
        })
        .await
        .expect("create owner user should succeed");

    let asset = repo
        .create_asset(NewAssetInput {
            owner_user_id: owner.id,
            title: "Suspend Target".to_string(),
            slug: uniq("suspend-target"),
            description: Some("asset for suspend audit test".to_string()),
            category: Some("finance".to_string()),
            tags: vec!["test".to_string()],
        })
        .await
        .expect("create asset should succeed");

    let request_id = format!("req-{}", Uuid::now_v7());
    let correlation_id = format!("corr-{}", Uuid::now_v7());
    let suspended = repo
        .suspend_asset(
            reviewer.id,
            asset.id,
            Some(request_id.clone()),
            Some(correlation_id.clone()),
        )
        .await
        .expect("suspend asset should succeed")
        .expect("suspended asset should exist");
    assert_eq!(suspended.status, "suspended");

    let audit_row = sqlx::query(
        "SELECT action, resource_type, resource_id, request_id, correlation_id FROM audit_logs WHERE request_id = $1 ORDER BY created_at DESC LIMIT 1",
    )
    .bind(&request_id)
    .fetch_one(&pool)
    .await
    .expect("query audit_logs should succeed");
    let action: String = audit_row.get("action");
    let resource_type: String = audit_row.get("resource_type");
    let resource_id: Uuid = audit_row.get("resource_id");
    let logged_request_id: Option<String> = audit_row.get("request_id");
    let logged_correlation_id: Option<String> = audit_row.get("correlation_id");
    assert_eq!(action, "asset.suspended");
    assert_eq!(resource_type, "asset");
    assert_eq!(resource_id, asset.id);
    assert_eq!(logged_request_id.as_deref(), Some(request_id.as_str()));
    assert_eq!(
        logged_correlation_id.as_deref(),
        Some(correlation_id.as_str())
    );

    let auth_audit_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(1)::bigint FROM auth_audit_logs WHERE event_type = 'asset.suspend' AND request_id = $1",
    )
    .bind(&request_id)
    .fetch_one(&pool)
    .await
    .expect("query auth_audit_logs should succeed");
    assert_eq!(auth_audit_count, 0);
}

#[tokio::test]
async fn start_review_moves_request_to_in_review_and_updates_asset() {
    let (repo, pool) = setup().await;
    let (_seller_id, admin_id, asset_id, version_id, review_request_id) =
        seed_pending_review_case(&repo, &pool).await;

    let started = repo
        .start_review(
            admin_id,
            asset_id,
            version_id,
            Some(format!("req-{}", Uuid::now_v7())),
            Some(format!("corr-{}", Uuid::now_v7())),
        )
        .await
        .expect("start review should succeed")
        .expect("start review should return row");
    assert_eq!(started.review_status, "in_review");

    let status: String = sqlx::query_scalar("SELECT review_status FROM data_assets WHERE id = $1")
        .bind(asset_id)
        .fetch_one(&pool)
        .await
        .expect("load asset review_status");
    assert_eq!(status, "in_review");

    let started_events: i64 = sqlx::query_scalar(
        "SELECT COUNT(1)::bigint FROM asset_review_events WHERE review_request_id=$1 AND action='started'",
    )
    .bind(review_request_id)
    .fetch_one(&pool)
    .await
    .expect("count started events");
    assert_eq!(started_events, 1);
}

#[tokio::test]
async fn cancel_review_marks_cancelled_and_writes_outbox() {
    let (repo, pool) = setup().await;
    let (seller_id, _admin_id, asset_id, _version_id, review_request_id) =
        seed_pending_review_case(&repo, &pool).await;

    let cancelled = repo
        .cancel_review(
            seller_id,
            asset_id,
            Some(format!("req-{}", Uuid::now_v7())),
            Some(format!("corr-{}", Uuid::now_v7())),
        )
        .await
        .expect("cancel review should succeed")
        .expect("cancel review should return row");
    assert_eq!(cancelled.review_status, "cancelled");

    let row = sqlx::query(
        "SELECT status, review_status, current_review_request_id FROM data_assets WHERE id=$1",
    )
    .bind(asset_id)
    .fetch_one(&pool)
    .await
    .expect("load updated asset");
    let asset_status: String = row.get("status");
    let review_status: Option<String> = row.get("review_status");
    let current_review_request_id: Option<Uuid> = row.get("current_review_request_id");
    assert_eq!(asset_status, "profile_ready");
    assert_eq!(review_status.as_deref(), Some("cancelled"));
    assert!(current_review_request_id.is_none());

    let outbox_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(1)::bigint FROM outbox_events WHERE event_type='asset.review.cancelled.v1' AND payload->>'review_request_id' = $1",
    )
    .bind(review_request_id.to_string())
    .fetch_one(&pool)
    .await
    .expect("count cancel outbox events");
    assert_eq!(outbox_count, 1);
}

#[tokio::test]
async fn review_status_and_history_queries_return_expected_payload() {
    let (repo, pool) = setup().await;
    let (seller_id, _admin_id, asset_id, version_id, review_request_id) =
        seed_pending_review_case(&repo, &pool).await;

    let status = repo
        .get_review_status(seller_id, asset_id)
        .await
        .expect("get review status should succeed")
        .expect("review status should exist");
    assert_eq!(status.asset_id, asset_id);
    assert_eq!(status.asset_status, "pending_review");
    assert!(status.review_version >= 1);
    let current = status.current_review.expect("current review");
    assert_eq!(current.review_request_id, review_request_id);
    assert_eq!(current.status, "pending_review");

    let history = repo
        .list_review_history(seller_id, asset_id)
        .await
        .expect("list review history should succeed");
    assert!(!history.is_empty());
    assert_eq!(history[0].review_request_id, review_request_id);

    let by_asset_version = repo
        .get_review_record(asset_id, version_id)
        .await
        .expect("get by asset/version should succeed")
        .expect("review record should exist");
    let by_request_id = repo
        .get_review_record_by_request_id(review_request_id)
        .await
        .expect("get by request id should succeed")
        .expect("review by request id should exist");
    assert_eq!(by_asset_version.id, by_request_id.id);

    let admin_by_asset_version = repo
        .get_review_record_admin(asset_id, version_id)
        .await
        .expect("get admin by asset/version should succeed")
        .expect("admin review record should exist");
    assert_eq!(admin_by_asset_version.id, by_asset_version.id);
    assert_eq!(admin_by_asset_version.review_round, 1);
    assert!(admin_by_asset_version.review_version >= 1);

    let admin_by_request_id = repo
        .get_review_record_admin_by_request_id(review_request_id)
        .await
        .expect("get admin by request id should succeed")
        .expect("admin review by request id should exist");
    assert_eq!(admin_by_request_id.id, by_request_id.id);
    assert_eq!(
        admin_by_request_id.review_version,
        admin_by_asset_version.review_version
    );
}

#[tokio::test]
async fn create_listing_for_approved_asset_writes_audit_event_and_outbox() {
    let (repo, pool) = setup().await;
    let (seller_id, asset_id, version_id) = seed_approved_asset_version(&repo, &pool).await;

    let request_id = format!("req-{}", Uuid::now_v7());
    let listing = repo
        .create_listing(
            seller_id,
            CreateListingRequest {
                asset_id,
                asset_version_id: version_id,
                title: "Approved Listing".to_string(),
                slug: uniq("approved-listing"),
                summary: "summary".to_string(),
                description: Some("desc".to_string()),
                visibility: ListingVisibility::Private,
                category_id: None,
                tags: vec!["phase5".to_string()],
                cover_object_key: None,
            },
            Some(format!("idem-{}", Uuid::now_v7())),
            Some(request_id.clone()),
            Some(format!("corr-{}", Uuid::now_v7())),
        )
        .await
        .expect("create listing should succeed");
    assert_eq!(listing.status, ListingStatus::Draft);

    let events: i64 = sqlx::query_scalar(
        "SELECT COUNT(1)::bigint FROM listing_events WHERE listing_id = $1 AND action = 'listing.created'",
    )
    .bind(listing.id)
    .fetch_one(&pool)
    .await
    .expect("count listing events");
    assert_eq!(events, 1);

    let audits: i64 = sqlx::query_scalar(
        "SELECT COUNT(1)::bigint FROM audit_logs WHERE resource_type='listing' AND resource_id=$1 AND action='listing.created' AND request_id=$2",
    )
    .bind(listing.id)
    .bind(request_id)
    .fetch_one(&pool)
    .await
    .expect("count audit logs");
    assert_eq!(audits, 1);

    let outbox_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(1)::bigint FROM outbox_events WHERE aggregate_type='listing' AND aggregate_id=$1 AND event_type='listing.created.v1'",
    )
    .bind(listing.id)
    .fetch_one(&pool)
    .await
    .expect("count outbox");
    assert_eq!(outbox_count, 1);
}

#[tokio::test]
async fn create_listing_rejects_non_approved_asset() {
    let (repo, _pool) = setup().await;
    let seller_id =
        create_user_with_role(&repo, domain_user::UserRole::Seller, "mk-non-approved").await;
    let asset = repo
        .create_asset(NewAssetInput {
            owner_user_id: seller_id,
            title: "Draft Asset".to_string(),
            slug: uniq("draft-asset"),
            description: None,
            category: None,
            tags: vec![],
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

    let err = repo
        .create_listing(
            seller_id,
            CreateListingRequest {
                asset_id: asset.id,
                asset_version_id: version.id,
                title: "Invalid Listing".to_string(),
                slug: uniq("invalid-listing"),
                summary: "summary".to_string(),
                description: None,
                visibility: ListingVisibility::Private,
                category_id: None,
                tags: vec![],
                cover_object_key: None,
            },
            None,
            None,
            None,
        )
        .await
        .expect_err("non-approved asset should be rejected");
    assert!(matches!(err, AppAssetError::Unprocessable(_)));
}

#[tokio::test]
async fn create_listing_rejects_other_owner_asset() {
    let (repo, pool) = setup().await;
    let (owner_id, asset_id, version_id) = seed_approved_asset_version(&repo, &pool).await;
    let other_seller_id =
        create_user_with_role(&repo, domain_user::UserRole::Seller, "mk-other").await;

    let err = repo
        .create_listing(
            other_seller_id,
            CreateListingRequest {
                asset_id,
                asset_version_id: version_id,
                title: "Other Seller Listing".to_string(),
                slug: uniq("other-seller-listing"),
                summary: "summary".to_string(),
                description: None,
                visibility: ListingVisibility::Private,
                category_id: None,
                tags: vec![],
                cover_object_key: None,
            },
            None,
            None,
            None,
        )
        .await
        .expect_err("other seller should be forbidden");
    assert!(matches!(err, AppAssetError::Forbidden));
    assert_ne!(owner_id, other_seller_id);
}

#[tokio::test]
async fn publish_listing_requires_active_sales_plan() {
    let (repo, pool) = setup().await;
    let (seller_id, asset_id, version_id) = seed_approved_asset_version(&repo, &pool).await;
    let listing =
        create_listing_for_approved_asset(&repo, seller_id, asset_id, version_id, &uniq("no-plan"))
            .await;

    let err = repo
        .publish_listing(
            seller_id,
            listing.id,
            Some(ListingVisibility::Public),
            Some("go live".to_string()),
            None,
            None,
        )
        .await
        .expect_err("publish without active sales plan should fail");
    assert!(matches!(err, AppAssetError::Unprocessable(_)));
}

#[tokio::test]
async fn publish_listing_succeeds_with_active_sales_plan_and_becomes_publicly_visible() {
    let (repo, pool) = setup().await;
    let (seller_id, asset_id, version_id) = seed_approved_asset_version(&repo, &pool).await;
    let listing = create_listing_for_approved_asset(
        &repo,
        seller_id,
        asset_id,
        version_id,
        &uniq("publish-ok"),
    )
    .await;

    let sales_plan = repo
        .create_sales_plan(
            seller_id,
            listing.id,
            CreateSalesPlanRequest {
                name: "Pro Plan".to_string(),
                description: Some("pro".to_string()),
                billing_model: BillingModel::OneTime,
                license_scope: LicenseScope::DownloadOnce,
                delivery_mode: DeliveryMode::Download,
                currency: "CNY".to_string(),
                price_amount: "88.123456".to_string(),
                valid_days: Some(30),
                download_limit: Some(10),
                api_call_limit: Some(1000),
                api_rate_limit_per_minute: Some(10),
                min_purchase_quantity: Some(1),
                max_purchase_quantity: Some(10),
                terms: serde_json::json!({"license":"basic"}),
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

    let published = repo
        .publish_listing(
            seller_id,
            listing.id,
            Some(ListingVisibility::Public),
            Some("go live".to_string()),
            Some(format!("req-{}", Uuid::now_v7())),
            Some(format!("corr-{}", Uuid::now_v7())),
        )
        .await
        .expect("publish listing should succeed")
        .expect("published listing should exist");
    assert_eq!(published.status, ListingStatus::Active);
    assert_eq!(published.visibility, ListingVisibility::Public);

    let public_listing = repo
        .get_public_listing_by_id(listing.id)
        .await
        .expect("get public listing should succeed");
    assert!(public_listing.is_some());

    let outbox_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(1)::bigint FROM outbox_events WHERE aggregate_id=$1 AND event_type='listing.published.v1'",
    )
    .bind(listing.id)
    .fetch_one(&pool)
    .await
    .expect("count publish outbox events");
    assert_eq!(outbox_count, 1);
}

#[tokio::test]
async fn second_active_listing_for_same_asset_version_is_rejected() {
    let (repo, pool) = setup().await;
    let (seller_id, asset_id, version_id) = seed_approved_asset_version(&repo, &pool).await;

    let listing1 = create_listing_for_approved_asset(
        &repo,
        seller_id,
        asset_id,
        version_id,
        &uniq("listing-a"),
    )
    .await;
    let listing2 = create_listing_for_approved_asset(
        &repo,
        seller_id,
        asset_id,
        version_id,
        &uniq("listing-b"),
    )
    .await;

    for listing in [listing1.clone(), listing2.clone()] {
        let plan = repo
            .create_sales_plan(
                seller_id,
                listing.id,
                CreateSalesPlanRequest {
                    name: "Plan".to_string(),
                    description: None,
                    billing_model: BillingModel::OneTime,
                    license_scope: LicenseScope::DownloadOnce,
                    delivery_mode: DeliveryMode::Download,
                    currency: "CNY".to_string(),
                    price_amount: "10".to_string(),
                    valid_days: Some(7),
                    download_limit: Some(1),
                    api_call_limit: Some(10),
                    api_rate_limit_per_minute: Some(1),
                    min_purchase_quantity: Some(1),
                    max_purchase_quantity: None,
                    terms: serde_json::json!({"license":"basic"}),
                },
                None,
                None,
                None,
            )
            .await
            .expect("create sales plan");
        repo.change_sales_plan_status(seller_id, plan.id, SalesPlanStatus::Active, None, None)
            .await
            .expect("activate sales plan");
    }

    repo.publish_listing(
        seller_id,
        listing1.id,
        Some(ListingVisibility::Public),
        None,
        None,
        None,
    )
    .await
    .expect("first listing publish should succeed");

    let err = repo
        .publish_listing(
            seller_id,
            listing2.id,
            Some(ListingVisibility::Public),
            None,
            None,
            None,
        )
        .await
        .expect_err("second listing publish should fail");
    assert!(matches!(err, AppAssetError::Conflict(_)));
}

#[tokio::test]
async fn force_unlist_hides_public_listing_and_restore_moves_to_paused() {
    let (repo, _pool) = setup().await;
    let (seller_id, asset_id, version_id) = seed_approved_asset_version(&repo, &_pool).await;
    let admin_id = create_user_with_role(&repo, domain_user::UserRole::Admin, "mk-admin").await;
    let listing = create_listing_for_approved_asset(
        &repo,
        seller_id,
        asset_id,
        version_id,
        &uniq("force-unlist"),
    )
    .await;

    let plan = repo
        .create_sales_plan(
            seller_id,
            listing.id,
            CreateSalesPlanRequest {
                name: "Force Plan".to_string(),
                description: None,
                billing_model: BillingModel::OneTime,
                license_scope: LicenseScope::DownloadOnce,
                delivery_mode: DeliveryMode::Download,
                currency: "CNY".to_string(),
                price_amount: "66.000001".to_string(),
                valid_days: Some(15),
                download_limit: Some(2),
                api_call_limit: Some(200),
                api_rate_limit_per_minute: Some(5),
                min_purchase_quantity: Some(1),
                max_purchase_quantity: None,
                terms: serde_json::json!({"license":"basic"}),
            },
            None,
            None,
            None,
        )
        .await
        .expect("create plan");
    repo.change_sales_plan_status(seller_id, plan.id, SalesPlanStatus::Active, None, None)
        .await
        .expect("activate plan");
    repo.publish_listing(
        seller_id,
        listing.id,
        Some(ListingVisibility::Public),
        None,
        None,
        None,
    )
    .await
    .expect("publish listing");

    let forced = repo
        .force_unlist_listing(
            admin_id,
            listing.id,
            "policy".to_string(),
            Some(format!("req-{}", Uuid::now_v7())),
            Some(format!("corr-{}", Uuid::now_v7())),
        )
        .await
        .expect("force unlist should succeed")
        .expect("listing should exist");
    assert_eq!(forced.status, ListingStatus::ForceUnlisted);

    let public_listing = repo
        .get_public_listing_by_id(listing.id)
        .await
        .expect("public read should succeed");
    assert!(public_listing.is_none());

    let plans = repo
        .list_sales_plans_for_listing_seller(seller_id, listing.id)
        .await
        .expect("list plans should succeed");
    assert_eq!(plans.len(), 1);
    assert_eq!(plans[0].status, SalesPlanStatus::Paused);

    let restored = repo
        .restore_listing(
            admin_id,
            listing.id,
            RestoreListingRequest {
                reason: Some("appeal passed".to_string()),
            },
            None,
            None,
        )
        .await
        .expect("restore should succeed")
        .expect("listing should exist");
    assert_eq!(restored.status, ListingStatus::Paused);
}

#[tokio::test]
async fn update_sales_plan_price_creates_new_version_row() {
    let (repo, pool) = setup().await;
    let (seller_id, asset_id, version_id) = seed_approved_asset_version(&repo, &pool).await;
    let listing = create_listing_for_approved_asset(
        &repo,
        seller_id,
        asset_id,
        version_id,
        &uniq("update-plan"),
    )
    .await;

    let created = repo
        .create_sales_plan(
            seller_id,
            listing.id,
            CreateSalesPlanRequest {
                name: "Starter".to_string(),
                description: None,
                billing_model: BillingModel::OneTime,
                license_scope: LicenseScope::DownloadOnce,
                delivery_mode: DeliveryMode::Download,
                currency: "CNY".to_string(),
                price_amount: "9.990000".to_string(),
                valid_days: Some(30),
                download_limit: Some(10),
                api_call_limit: Some(100),
                api_rate_limit_per_minute: Some(10),
                min_purchase_quantity: Some(1),
                max_purchase_quantity: None,
                terms: serde_json::json!({"license":"basic"}),
            },
            None,
            None,
            None,
        )
        .await
        .expect("create sales plan");

    let updated = repo
        .update_sales_plan(
            seller_id,
            created.id,
            UpdateSalesPlanRequest {
                name: None,
                description: None,
                billing_model: None,
                license_scope: None,
                delivery_mode: None,
                currency: None,
                price_amount: Some("19.123456".to_string()),
                valid_days: Some(60),
                download_limit: None,
                api_call_limit: None,
                api_rate_limit_per_minute: None,
                min_purchase_quantity: None,
                max_purchase_quantity: None,
                terms: None,
            },
            Some(format!("req-{}", Uuid::now_v7())),
            Some(format!("corr-{}", Uuid::now_v7())),
        )
        .await
        .expect("update sales plan")
        .expect("updated row should exist");
    assert_eq!(updated.active_version_no, 2);
    assert_eq!(updated.price_amount, "19.123456");

    let version_rows: i64 = sqlx::query_scalar(
        "SELECT COUNT(1)::bigint FROM sales_plan_versions WHERE sales_plan_id=$1",
    )
    .bind(created.id)
    .fetch_one(&pool)
    .await
    .expect("count plan versions");
    assert_eq!(version_rows, 2);
}

#[test]
fn listing_status_transition_rules_match_phase5() {
    assert!(validate_listing_transition(ListingStatus::Draft, ListingStatus::Active).is_ok());
    assert!(validate_listing_transition(ListingStatus::Draft, ListingStatus::Archived).is_ok());
    assert!(validate_listing_transition(ListingStatus::Active, ListingStatus::Paused).is_ok());
    assert!(validate_listing_transition(ListingStatus::Active, ListingStatus::Archived).is_ok());
    assert!(
        validate_listing_transition(ListingStatus::Active, ListingStatus::ForceUnlisted).is_ok()
    );
    assert!(validate_listing_transition(ListingStatus::Paused, ListingStatus::Active).is_ok());
    assert!(validate_listing_transition(ListingStatus::Paused, ListingStatus::Archived).is_ok());
    assert!(
        validate_listing_transition(ListingStatus::Paused, ListingStatus::ForceUnlisted).is_ok()
    );
    assert!(
        validate_listing_transition(ListingStatus::ForceUnlisted, ListingStatus::Paused).is_ok()
    );
    assert!(validate_listing_transition(ListingStatus::Archived, ListingStatus::Active).is_err());
}

#[test]
fn sales_plan_status_transition_rules_match_phase5() {
    assert!(
        validate_sales_plan_transition(SalesPlanStatus::Draft, SalesPlanStatus::Active).is_ok()
    );
    assert!(
        validate_sales_plan_transition(SalesPlanStatus::Draft, SalesPlanStatus::Archived).is_ok()
    );
    assert!(
        validate_sales_plan_transition(SalesPlanStatus::Active, SalesPlanStatus::Paused).is_ok()
    );
    assert!(
        validate_sales_plan_transition(SalesPlanStatus::Active, SalesPlanStatus::Archived).is_ok()
    );
    assert!(
        validate_sales_plan_transition(SalesPlanStatus::Paused, SalesPlanStatus::Active).is_ok()
    );
    assert!(
        validate_sales_plan_transition(SalesPlanStatus::Paused, SalesPlanStatus::Archived).is_ok()
    );
    assert!(
        validate_sales_plan_transition(SalesPlanStatus::Archived, SalesPlanStatus::Active).is_err()
    );
}

#[test]
fn map_asset_error_message_maps_listing_slug_conflict() {
    let err = map_asset_error_message(
        "duplicate key value violates unique constraint \"uq_listings_slug\" (SQLSTATE 23505)",
    );
    assert!(matches!(
        err,
        AppAssetError::Conflict(ref msg) if msg == "listing slug already exists"
    ));
}

#[test]
fn map_asset_error_message_maps_active_listing_per_version_conflict() {
    let err = map_asset_error_message(
        "duplicate key value violates unique constraint \"uq_listings_one_active_per_asset_version\" (SQLSTATE 23505)",
    );
    assert!(matches!(
        err,
        AppAssetError::Conflict(ref msg)
        if msg == "active listing already exists for this asset version"
    ));
}
