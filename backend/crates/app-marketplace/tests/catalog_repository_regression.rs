use app_assets::{
    AssetRepository, BillingModel, CreateListingRequest, CreateSalesPlanRequest, DeliveryMode,
    LicenseScope, ListingVisibility, NewAssetInput, NewAssetVersionInput, SalesPlanStatus,
};
use app_auth::{NewUserRecord, UserRepository};
use app_marketplace::{
    CatalogIndexJobType, CatalogSearchQuery, CatalogService, CatalogTrackingContext,
};
use domain_user::UserRole;
use infra_config::AppConfig;
use infra_db::{connect_database, run_migrations};
use infra_persistence::SqlxAuthRepositories;
use serial_test::serial;
use sqlx::{PgPool, Row};
use time::{Duration, OffsetDateTime};
use tokio::sync::OnceCell;
use uuid::Uuid;

static TEST_DB_MIGRATIONS: OnceCell<()> = OnceCell::const_new();

#[derive(Clone)]
struct TestCtx {
    pool: PgPool,
    repo: SqlxAuthRepositories,
    service: CatalogService,
}

async fn setup() -> TestCtx {
    let mut cfg = AppConfig::load().expect("config should load");
    cfg.catalog.indexer.enabled = true;
    cfg.catalog.indexer.batch_size = 64;
    cfg.catalog.indexer.lock_seconds = 30;
    cfg.catalog.indexer.worker_id_prefix = "catalog-repo-regression".to_string();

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
    let repo = SqlxAuthRepositories::new(pool.clone());
    let service = CatalogService::new(
        pool.clone(),
        None,
        cfg.catalog.clone(),
        cfg.nats.environment.clone(),
    );

    TestCtx {
        pool,
        repo,
        service,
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
) -> (Uuid, Uuid, Uuid, Uuid, Uuid) {
    let seller_id = create_user(repo, UserRole::Seller, "catalog-repo-seller").await;

    let asset = repo
        .create_asset(NewAssetInput {
            owner_user_id: seller_id,
            title: "Repo Test Asset".to_string(),
            slug: uniq("repo-asset"),
            description: Some("asset for catalog repository regression tests".to_string()),
            category: Some("finance".to_string()),
            tags: vec!["catalog".to_string()],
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
            content_fingerprint='repo-content-hash-v1',
            schema_fingerprint='repo-schema-hash-v1',
            row_count=256,
            table_count=4,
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
                title: "Repo Test Listing".to_string(),
                slug: uniq("repo-listing"),
                summary: "listing for catalog repository regression".to_string(),
                description: Some("listing description".to_string()),
                visibility: ListingVisibility::Private,
                category_id: None,
                tags: vec!["repo".to_string(), "catalog".to_string()],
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
                name: "Catalog One-time".to_string(),
                description: Some("plan".to_string()),
                billing_model: BillingModel::OneTime,
                license_scope: LicenseScope::DownloadOnce,
                delivery_mode: DeliveryMode::Download,
                currency: "CNY".to_string(),
                price_amount: "199.99".to_string(),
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

    (seller_id, asset.id, version.id, listing.id, sales_plan.id)
}

async fn promote_job_priority(pool: &PgPool, job_id: Uuid) {
    sqlx::query(
        "UPDATE catalog_index_jobs SET priority = -9999, scheduled_at = NOW(), updated_at = NOW() WHERE id = $1",
    )
    .bind(job_id)
    .execute(pool)
    .await
    .expect("promote job priority should succeed");
}

async fn process_job_until_completed(
    service: &CatalogService,
    pool: &PgPool,
    job_id: Uuid,
    retries: usize,
) {
    for _ in 0..retries {
        promote_job_priority(pool, job_id).await;
        service
            .process_index_jobs_once()
            .await
            .expect("processing index jobs should succeed");

        let status: Option<String> =
            sqlx::query_scalar("SELECT status FROM catalog_index_jobs WHERE id = $1")
                .bind(job_id)
                .fetch_optional(pool)
                .await
                .expect("query index job status should succeed");

        match status.as_deref() {
            Some("completed") => return,
            Some("failed") => panic!("index job unexpectedly failed"),
            Some("dead") => panic!("index job unexpectedly marked dead"),
            _ => continue,
        }
    }
    let final_status: Option<String> =
        sqlx::query_scalar("SELECT status FROM catalog_index_jobs WHERE id = $1")
            .bind(job_id)
            .fetch_optional(pool)
            .await
            .expect("query final index job status should succeed");
    panic!(
        "index job was not completed within retry budget; final_status={:?}",
        final_status
    );
}

#[tokio::test]
#[serial]
async fn catalog_products_upsert_updates_existing_row_and_search_document() {
    let ctx = setup().await;
    let (_seller_id, asset_id, version_id, listing_id, _sales_plan_id) =
        seed_active_public_listing_and_plan(&ctx.repo, &ctx.pool).await;

    let existing_product_id = Uuid::now_v7();
    let stale_slug = uniq("stale-slug");

    sqlx::query(
        r#"
        INSERT INTO catalog_products (
            id, asset_id, asset_version_id, listing_id, seller_id, public_slug, title, subtitle,
            summary, description, cover_image_url, status, visibility, review_status, asset_status,
            listing_status, data_domain, data_region, data_update_frequency, data_time_coverage,
            quality_score, quality_grade, quality_summary, chain_verified, chain_proof_summary,
            delivery_modes, min_price_cents, max_price_cents, currency, sales_plan_count,
            sample_available, preview_available, published_at, last_indexed_at, created_at, updated_at
        ) VALUES (
            $1, $2, $3, $4,
            (SELECT seller_id FROM listings WHERE id = $4),
            $5, 'stale title', NULL,
            'stale summary', 'stale description', NULL, 'draft', 'private', 'pending', 'pending',
            'draft', NULL, NULL, NULL, '{}'::jsonb,
            NULL, NULL, '{}'::jsonb, false, '{}'::jsonb,
            ARRAY[]::text[], NULL, NULL, 'CNY', 0,
            false, false, NULL, NULL, NOW(), NOW()
        )
        "#,
    )
    .bind(existing_product_id)
    .bind(asset_id)
    .bind(version_id)
    .bind(listing_id)
    .bind(&stale_slug)
    .execute(&ctx.pool)
    .await
    .expect("insert stale catalog product should succeed");

    let job = ctx
        .service
        .enqueue_index_job(
            None,
            "listing".to_string(),
            listing_id,
            CatalogIndexJobType::UpsertProduct,
            "listing.published.v1",
        )
        .await
        .expect("enqueue index job should succeed");

    process_job_until_completed(&ctx.service, &ctx.pool, job.id, 64).await;

    let row = sqlx::query(
        r#"
        SELECT id, title, summary, status, visibility, listing_status, public_slug
        FROM catalog_products
        WHERE asset_id = $1 AND listing_id = $2
        "#,
    )
    .bind(asset_id)
    .bind(listing_id)
    .fetch_one(&ctx.pool)
    .await
    .expect("catalog product query should succeed");

    let product_id: Uuid = row.try_get("id").expect("id should exist");
    let title: String = row.try_get("title").expect("title should exist");
    let summary: String = row.try_get("summary").expect("summary should exist");
    let status: String = row.try_get("status").expect("status should exist");
    let visibility: String = row.try_get("visibility").expect("visibility should exist");
    let listing_status: String = row
        .try_get("listing_status")
        .expect("listing_status should exist");
    let public_slug: String = row
        .try_get("public_slug")
        .expect("public_slug should exist");

    assert_eq!(
        product_id, existing_product_id,
        "upsert must keep existing row id"
    );
    assert_eq!(title, "Repo Test Listing");
    assert_eq!(summary, "listing for catalog repository regression");
    assert_eq!(status, "published");
    assert_eq!(visibility, "public");
    assert_eq!(listing_status, "active");
    assert_eq!(
        public_slug, stale_slug,
        "upsert should preserve existing public slug for stable SEO links"
    );

    let doc_row = sqlx::query(
        r#"
        SELECT catalog_product_id, title, summary, search_text
        FROM catalog_search_documents
        WHERE catalog_product_id = $1
        "#,
    )
    .bind(existing_product_id)
    .fetch_one(&ctx.pool)
    .await
    .expect("search document should exist");

    let doc_title: String = doc_row.try_get("title").expect("doc title should exist");
    let doc_summary: String = doc_row
        .try_get("summary")
        .expect("doc summary should exist");
    let search_text: String = doc_row
        .try_get("search_text")
        .expect("doc search_text should exist");

    assert_eq!(doc_title, "Repo Test Listing");
    assert_eq!(doc_summary, "listing for catalog repository regression");
    assert!(
        search_text.to_lowercase().contains("repo test listing"),
        "search_text should include listing title"
    );
}

#[tokio::test]
#[serial]
async fn catalog_snapshot_version_increments_across_reindex_runs() {
    let ctx = setup().await;
    let (_seller_id, _asset_id, _version_id, listing_id, _sales_plan_id) =
        seed_active_public_listing_and_plan(&ctx.repo, &ctx.pool).await;

    let first_job = ctx
        .service
        .enqueue_index_job(
            None,
            "listing".to_string(),
            listing_id,
            CatalogIndexJobType::UpsertProduct,
            "listing.published.v1",
        )
        .await
        .expect("enqueue first job should succeed");
    process_job_until_completed(&ctx.service, &ctx.pool, first_job.id, 64).await;

    let product_id: Uuid = sqlx::query_scalar(
        "SELECT id FROM catalog_products WHERE listing_id = $1 ORDER BY created_at DESC LIMIT 1",
    )
    .bind(listing_id)
    .fetch_one(&ctx.pool)
    .await
    .expect("catalog product should exist after first index");

    let second_job = ctx
        .service
        .enqueue_index_job(
            Some(product_id),
            "listing".to_string(),
            listing_id,
            CatalogIndexJobType::RefreshSnapshot,
            "quality.report.generated.v1",
        )
        .await
        .expect("enqueue second job should succeed");
    process_job_until_completed(&ctx.service, &ctx.pool, second_job.id, 64).await;

    let versions: Vec<i32> = sqlx::query_scalar(
        "SELECT snapshot_version FROM catalog_product_snapshots WHERE catalog_product_id = $1 ORDER BY snapshot_version ASC",
    )
    .bind(product_id)
    .fetch_all(&ctx.pool)
    .await
    .expect("snapshot versions should query successfully");

    assert_eq!(
        versions,
        vec![1, 2],
        "snapshot version should increment deterministically"
    );
}

#[tokio::test]
#[serial]
async fn catalog_index_jobs_skip_locked_claims_distinct_jobs_under_concurrency() {
    let ctx = setup().await;
    let run_key = uniq("skip-locked-regression");

    let first_job_id = Uuid::now_v7();
    let second_job_id = Uuid::now_v7();
    let first_idempotency = format!("{run_key}-a");
    let second_idempotency = format!("{run_key}-b");

    sqlx::query(
        r#"
        INSERT INTO catalog_index_jobs (
            id, product_id, source_type, source_id, job_type, status, priority,
            idempotency_key, scheduled_at, locked_by, locked_until, attempts, max_attempts,
            last_error, created_at, updated_at
        ) VALUES
            ($1, NULL, 'manual', $3, 'upsert_product', 'pending', -5000, $5, NOW(), NULL, NULL, 0, 10, NULL, NOW(), NOW()),
            ($2, NULL, 'manual', $4, 'upsert_product', 'pending', -4999, $6, NOW(), NULL, NULL, 0, 10, NULL, NOW(), NOW())
        "#,
    )
    .bind(first_job_id)
    .bind(second_job_id)
    .bind(Uuid::now_v7())
    .bind(Uuid::now_v7())
    .bind(&first_idempotency)
    .bind(&second_idempotency)
    .execute(&ctx.pool)
    .await
    .expect("insert pending jobs should succeed");

    let claim_sql = r#"
        WITH picked AS (
            SELECT id
              FROM catalog_index_jobs
             WHERE status IN ('pending','failed')
               AND scheduled_at <= NOW()
               AND attempts < max_attempts
               AND idempotency_key LIKE $4
             ORDER BY priority ASC, scheduled_at ASC, created_at ASC
             LIMIT $1
             FOR UPDATE SKIP LOCKED
        )
        UPDATE catalog_index_jobs j
           SET status = 'locked',
               locked_by = $2,
               locked_until = NOW() + ($3::text || ' seconds')::interval,
               attempts = attempts + 1,
               updated_at = NOW()
          FROM picked
         WHERE j.id = picked.id
        RETURNING j.id
    "#;

    let like_pattern = format!("{run_key}-%");

    let mut tx1 = ctx.pool.begin().await.expect("begin tx1 should succeed");
    let claimed_1: Uuid = sqlx::query_scalar(claim_sql)
        .bind(1_i64)
        .bind("repo-concurrency-worker-1")
        .bind(30_i64)
        .bind(&like_pattern)
        .fetch_one(&mut *tx1)
        .await
        .expect("tx1 should claim a job");

    let mut tx2 = ctx.pool.begin().await.expect("begin tx2 should succeed");
    let claimed_2: Uuid = sqlx::query_scalar(claim_sql)
        .bind(1_i64)
        .bind("repo-concurrency-worker-2")
        .bind(30_i64)
        .bind(&like_pattern)
        .fetch_one(&mut *tx2)
        .await
        .expect("tx2 should claim a distinct job due to SKIP LOCKED");

    assert_ne!(
        claimed_1, claimed_2,
        "concurrent claims must lock different jobs"
    );

    tx1.commit().await.expect("commit tx1 should succeed");
    tx2.commit().await.expect("commit tx2 should succeed");
}

#[tokio::test]
#[serial]
async fn metrics_last_viewed_and_click_are_updated_realtime_after_public_activity() {
    let ctx = setup().await;
    let (_seller_id, _asset_id, _version_id, listing_id, _sales_plan_id) =
        seed_active_public_listing_and_plan(&ctx.repo, &ctx.pool).await;

    let first_job = ctx
        .service
        .enqueue_index_job(
            None,
            "listing".to_string(),
            listing_id,
            CatalogIndexJobType::UpsertProduct,
            "listing.published.v1",
        )
        .await
        .expect("enqueue initial index job should succeed");
    process_job_until_completed(&ctx.service, &ctx.pool, first_job.id, 64).await;

    let unique_phrase = uniq("metrics-realtime-keyword");
    sqlx::query("UPDATE listings SET title=$2, summary=$3, updated_at=NOW() WHERE id=$1")
        .bind(listing_id)
        .bind(format!("Repo Listing {unique_phrase}"))
        .bind(format!("Summary {unique_phrase}"))
        .execute(&ctx.pool)
        .await
        .expect("update listing title/summary should succeed");

    let refresh_job = ctx
        .service
        .enqueue_index_job(
            None,
            "listing".to_string(),
            listing_id,
            CatalogIndexJobType::UpsertProduct,
            "listing.updated.v1",
        )
        .await
        .expect("enqueue refresh index job should succeed");
    process_job_until_completed(&ctx.service, &ctx.pool, refresh_job.id, 64).await;

    let product_row = sqlx::query(
        "SELECT id, public_slug FROM catalog_products WHERE listing_id = $1 ORDER BY updated_at DESC LIMIT 1",
    )
    .bind(listing_id)
    .fetch_one(&ctx.pool)
    .await
    .expect("catalog product should exist");
    let product_id: Uuid = product_row.try_get("id").expect("product id should exist");
    let public_slug: String = product_row
        .try_get("public_slug")
        .expect("public slug should exist");

    let before_row = sqlx::query(
        "SELECT last_viewed_at, view_count, click_count FROM marketplace_metrics WHERE product_id=$1",
    )
    .bind(product_id)
    .fetch_one(&ctx.pool)
    .await
    .expect("marketplace metrics row should exist after indexing");
    let before_last_viewed: Option<OffsetDateTime> = before_row
        .try_get("last_viewed_at")
        .expect("last_viewed_at should parse");
    let before_view_count: i64 = before_row
        .try_get("view_count")
        .expect("view_count should parse");
    let before_click_count: i64 = before_row
        .try_get("click_count")
        .expect("click_count should parse");
    assert!(
        before_last_viewed.is_none(),
        "freshly indexed product should not have view timestamp yet"
    );

    let search_response = ctx
        .service
        .search_public_products(
            CatalogSearchQuery {
                q: Some(unique_phrase.clone()),
                ..CatalogSearchQuery::default()
            },
            CatalogTrackingContext {
                anonymous_id: Some(uniq("anon")),
                request_id: Some(uniq("req")),
                ..CatalogTrackingContext::default()
            },
        )
        .await
        .expect("public search should succeed");
    assert!(
        search_response
            .items
            .iter()
            .any(|item| item.id == product_id),
        "search result should include indexed product"
    );

    let after_search_row = sqlx::query(
        "SELECT last_viewed_at, view_count, click_count FROM marketplace_metrics WHERE product_id=$1",
    )
    .bind(product_id)
    .fetch_one(&ctx.pool)
    .await
    .expect("marketplace metrics row should exist");
    let after_search_last_viewed: Option<OffsetDateTime> = after_search_row
        .try_get("last_viewed_at")
        .expect("last_viewed_at should parse");
    let after_search_view_count: i64 = after_search_row
        .try_get("view_count")
        .expect("view_count should parse");
    let after_search_click_count: i64 = after_search_row
        .try_get("click_count")
        .expect("click_count should parse");
    assert!(
        after_search_last_viewed.is_some(),
        "search impression should update last_viewed_at immediately"
    );
    assert!(
        after_search_view_count >= before_view_count + 1,
        "view_count should increase after search impressions"
    );
    assert_eq!(
        after_search_click_count, before_click_count,
        "search impression should not increase click_count"
    );

    let _detail = ctx
        .service
        .get_public_product_by_slug(
            &public_slug,
            CatalogTrackingContext {
                anonymous_id: Some(uniq("anon-detail")),
                request_id: Some(uniq("req-detail")),
                ..CatalogTrackingContext::default()
            },
        )
        .await
        .expect("public detail should succeed");

    let after_detail_row = sqlx::query(
        "SELECT last_viewed_at, view_count, click_count FROM marketplace_metrics WHERE product_id=$1",
    )
    .bind(product_id)
    .fetch_one(&ctx.pool)
    .await
    .expect("marketplace metrics row should exist");
    let after_detail_last_viewed: Option<OffsetDateTime> = after_detail_row
        .try_get("last_viewed_at")
        .expect("last_viewed_at should parse");
    let after_detail_view_count: i64 = after_detail_row
        .try_get("view_count")
        .expect("view_count should parse");
    let after_detail_click_count: i64 = after_detail_row
        .try_get("click_count")
        .expect("click_count should parse");
    assert!(
        after_detail_last_viewed >= after_search_last_viewed,
        "detail view should keep last_viewed_at monotonic"
    );
    assert!(
        after_detail_view_count >= after_search_view_count + 1,
        "detail impression should increase view_count"
    );
    assert!(
        after_detail_click_count >= after_search_click_count + 1,
        "detail view should increase click_count"
    );
}

#[tokio::test]
#[serial]
async fn metrics_last_ordered_realtime_update_is_monotonic_for_listing() {
    let ctx = setup().await;
    let (_seller_id, _asset_id, _version_id, listing_id, _sales_plan_id) =
        seed_active_public_listing_and_plan(&ctx.repo, &ctx.pool).await;

    let first_job = ctx
        .service
        .enqueue_index_job(
            None,
            "listing".to_string(),
            listing_id,
            CatalogIndexJobType::UpsertProduct,
            "listing.published.v1",
        )
        .await
        .expect("enqueue initial index job should succeed");
    process_job_until_completed(&ctx.service, &ctx.pool, first_job.id, 64).await;

    let product_id: Uuid = sqlx::query_scalar(
        "SELECT id FROM catalog_products WHERE listing_id = $1 ORDER BY created_at DESC LIMIT 1",
    )
    .bind(listing_id)
    .fetch_one(&ctx.pool)
    .await
    .expect("catalog product should exist");

    let t1 = OffsetDateTime::now_utc();
    ctx.service
        .touch_metrics_last_ordered_for_listing(listing_id, t1)
        .await
        .expect("first last_ordered touch should succeed");

    let recorded_t1: Option<OffsetDateTime> =
        sqlx::query_scalar("SELECT last_ordered_at FROM marketplace_metrics WHERE product_id = $1")
            .bind(product_id)
            .fetch_one(&ctx.pool)
            .await
            .expect("query last_ordered_at after first touch should succeed");
    let recorded_t1 = recorded_t1.expect("last_ordered_at should be populated");
    assert!(recorded_t1 <= t1);
    assert!(recorded_t1 >= t1 - Duration::milliseconds(1));

    let older = t1 - Duration::minutes(30);
    ctx.service
        .touch_metrics_last_ordered_for_listing(listing_id, older)
        .await
        .expect("older timestamp touch should succeed");

    let recorded_after_older: Option<OffsetDateTime> =
        sqlx::query_scalar("SELECT last_ordered_at FROM marketplace_metrics WHERE product_id = $1")
            .bind(product_id)
            .fetch_one(&ctx.pool)
            .await
            .expect("query last_ordered_at after older touch should succeed");
    let recorded_after_older = recorded_after_older.expect("last_ordered_at should remain set");
    assert_eq!(
        recorded_after_older, recorded_t1,
        "older timestamp must not roll back last_ordered_at"
    );

    let newer = t1 + Duration::minutes(30);
    ctx.service
        .touch_metrics_last_ordered_for_listing(listing_id, newer)
        .await
        .expect("newer timestamp touch should succeed");

    let recorded_after_newer: Option<OffsetDateTime> =
        sqlx::query_scalar("SELECT last_ordered_at FROM marketplace_metrics WHERE product_id = $1")
            .bind(product_id)
            .fetch_one(&ctx.pool)
            .await
            .expect("query last_ordered_at after newer touch should succeed");
    let recorded_after_newer = recorded_after_newer.expect("last_ordered_at should stay set");
    assert!(recorded_after_newer <= newer);
    assert!(recorded_after_newer >= newer - Duration::milliseconds(1));
    assert!(
        recorded_after_newer >= recorded_after_older,
        "newer timestamp should advance last_ordered_at"
    );
}
