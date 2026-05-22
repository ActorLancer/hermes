use std::{collections::HashMap, sync::Arc, time::Duration};

use app_outbox::{NewOutboxEvent, OutboxWriter};
use async_trait::async_trait;
use domain_marketplace::{
    CatalogCategorySummary, CatalogCurationStatus, CatalogCurationSummary, CatalogFacetBucket,
    CatalogFacets, CatalogFavoriteSummary, CatalogHideProductRequest, CatalogIndexJobSummary,
    CatalogIndexJobType, CatalogMarketplaceMetrics, CatalogPreviewField, CatalogPreviewSummary,
    CatalogProductCard, CatalogProductDetail, CatalogProductStatus,
    CatalogPublicProfileUpsertRequest, CatalogPurchaseIntentNext, CatalogPurchaseIntentRequest,
    CatalogPurchaseIntentResponse, CatalogPurchasePriceSnapshot, CatalogRecentlyViewedSummary,
    CatalogRestoreProductRequest, CatalogSearchResponse, CatalogSearchSort,
    CatalogSellerPublicProfile, CatalogTagStatus, CatalogTagSummary, normalize_catalog_slug,
};
use infra_config::{
    CatalogConfig, CatalogSearchFreshnessConfig, CatalogSearchRelevanceWeightsConfig,
};
use infra_outbox_pg::PgOutboxRepository;
use infra_redis::RedisState;
use rust_decimal::Decimal;
use rust_decimal::prelude::ToPrimitive;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::{PgPool, Postgres, QueryBuilder, Row, Transaction, postgres::PgRow};
use thiserror::Error;
use time::OffsetDateTime;
use tracing::{error, info, warn};
use uuid::Uuid;

use crate::{SalesPlanStatus, SalesPlanSummary};

#[derive(Clone)]
pub struct CatalogService {
    pool: PgPool,
    redis: Option<Arc<RedisState>>,
    config: CatalogConfig,
    env: String,
    search_engine: Arc<dyn CatalogSearchEngine>,
}

pub type CatalogResult<T> = Result<T, CatalogError>;

#[derive(Debug, Error)]
pub enum CatalogError {
    #[error("{0}")]
    InvalidInput(String),
    #[error("not found")]
    NotFound,
    #[error("forbidden")]
    Forbidden,
    #[error("{0}")]
    Conflict(String),
    #[error("{0}")]
    Unprocessable(String),
    #[error("{0}")]
    ServiceUnavailable(String),
    #[error("internal error")]
    Internal,
    #[error("public product not found")]
    PublicProductNotFound,
    #[error("seller public profile not found")]
    SellerProfileNotFound,
    #[error("sales plan not found")]
    SalesPlanNotFound,
    #[error("seller product not found")]
    SellerProductNotFound,
    #[error("admin product not found")]
    AdminProductNotFound,
    #[error("listing context not found")]
    ListingContextNotFound,
    #[error("purchase plan does not match product listing")]
    PurchasePlanProductMismatch,
    #[error("sales plan inactive")]
    PurchaseSalesPlanInactive,
    #[error("buyer cannot purchase own product")]
    PurchaseSelfForbidden,
    #[error("buyer account is not active")]
    PurchaseBuyerInactive,
    #[error("buyer email is not verified")]
    PurchaseBuyerEmailNotVerified,
    #[error("listing offline")]
    PurchaseListingOffline,
    #[error("asset not approved")]
    PurchaseAssetNotApproved,
    #[error("asset not sellable")]
    PurchaseAssetNotSellable,
    #[error("asset version inactive")]
    PurchaseAssetVersionInactive,
    #[error("seller suspended")]
    PurchaseSellerSuspended,
    #[error("quantity below minimum purchase quantity")]
    PurchaseQuantityBelowMin,
    #[error("quantity exceeds maximum purchase quantity")]
    PurchaseQuantityExceedsMax,
    #[error("invalid price_amount")]
    PriceAmountInvalid,
    #[error("price amount out of range")]
    PriceAmountOutOfRange,
    #[error("catalog serialization failed")]
    SerializationFailed,
    #[error("catalog outbox operation failed")]
    OutboxOperationFailed,
}

impl CatalogError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::InvalidInput(_) => "invalid_input",
            Self::NotFound => "not_found",
            Self::Forbidden => "forbidden",
            Self::Conflict(_) => "conflict",
            Self::Unprocessable(_) => "unprocessable",
            Self::ServiceUnavailable(_) => "service_unavailable",
            Self::Internal => "internal",
            Self::PublicProductNotFound => "public_product_not_found",
            Self::SellerProfileNotFound => "seller_profile_not_found",
            Self::SalesPlanNotFound => "sales_plan_not_found",
            Self::SellerProductNotFound => "seller_product_not_found",
            Self::AdminProductNotFound => "admin_product_not_found",
            Self::ListingContextNotFound => "listing_context_not_found",
            Self::PurchasePlanProductMismatch => "purchase_plan_product_mismatch",
            Self::PurchaseSalesPlanInactive => "purchase_sales_plan_inactive",
            Self::PurchaseSelfForbidden => "purchase_self_forbidden",
            Self::PurchaseBuyerInactive => "purchase_buyer_inactive",
            Self::PurchaseBuyerEmailNotVerified => "purchase_buyer_email_not_verified",
            Self::PurchaseListingOffline => "purchase_listing_offline",
            Self::PurchaseAssetNotApproved => "purchase_asset_not_approved",
            Self::PurchaseAssetNotSellable => "purchase_asset_not_sellable",
            Self::PurchaseAssetVersionInactive => "purchase_asset_version_inactive",
            Self::PurchaseSellerSuspended => "purchase_seller_suspended",
            Self::PurchaseQuantityBelowMin => "purchase_quantity_below_min",
            Self::PurchaseQuantityExceedsMax => "purchase_quantity_exceeds_max",
            Self::PriceAmountInvalid => "price_amount_invalid",
            Self::PriceAmountOutOfRange => "price_amount_out_of_range",
            Self::SerializationFailed => "serialization_failed",
            Self::OutboxOperationFailed => "outbox_operation_failed",
        }
    }
}

fn validate_purchase_intent_static_checks(
    product: &CatalogProductCard,
    plan: &SalesPlanSummary,
    buyer_id: Uuid,
    quantity: i32,
) -> CatalogResult<()> {
    if product.public_slug.trim().is_empty() {
        return Err(CatalogError::PublicProductNotFound);
    }
    if plan.status != SalesPlanStatus::Active {
        return Err(CatalogError::PurchaseSalesPlanInactive);
    }
    if buyer_id == product.seller_id {
        return Err(CatalogError::PurchaseSelfForbidden);
    }
    if quantity < plan.min_purchase_quantity {
        return Err(CatalogError::PurchaseQuantityBelowMin);
    }
    if let Some(max) = plan.max_purchase_quantity
        && quantity > max
    {
        return Err(CatalogError::PurchaseQuantityExceedsMax);
    }
    Ok(())
}

fn is_purchase_email_verified(verified_at: OffsetDateTime) -> bool {
    verified_at > OffsetDateTime::UNIX_EPOCH
}

const MAX_PREVIEW_FIELDS: usize = 200;
const MAX_SEARCH_DATA_FIELDS: usize = 128;
const CLAIM_INDEX_JOBS_SQL: &str = r#"
            WITH picked AS (
                SELECT id
                  FROM catalog_index_jobs
                 WHERE status IN ('pending','failed')
                   AND scheduled_at <= NOW()
                   AND attempts < max_attempts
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
            RETURNING j.*
            "#;

impl CatalogService {
    pub fn new(
        pool: PgPool,
        redis: Option<Arc<RedisState>>,
        config: CatalogConfig,
        env: String,
    ) -> Self {
        let search_engine: Arc<dyn CatalogSearchEngine> = if config
            .search
            .provider
            .eq_ignore_ascii_case("meilisearch")
        {
            warn!(
                endpoint = %config.search.meilisearch_endpoint,
                "catalog search provider set to meilisearch; using postgres fallback until meilisearch adapter is fully enabled"
            );
            Arc::new(MeilisearchCatalogSearchEngine {
                endpoint: config.search.meilisearch_endpoint.clone(),
                fallback: PostgresCatalogSearchEngine {
                    language: config.search.postgres_language.clone(),
                    trigram_threshold: config.search.trigram_threshold,
                    relevance_weights: config.search.relevance_weights.clone(),
                    freshness: config.search.freshness.clone(),
                },
            })
        } else {
            Arc::new(PostgresCatalogSearchEngine {
                language: config.search.postgres_language.clone(),
                trigram_threshold: config.search.trigram_threshold,
                relevance_weights: config.search.relevance_weights.clone(),
                freshness: config.search.freshness.clone(),
            })
        };

        Self {
            pool,
            redis,
            config,
            env,
            search_engine,
        }
    }

    pub fn public_catalog_slug(title: &str, seller_public_slug: &str, id: Uuid) -> String {
        let title_slug = normalize_catalog_slug(title);
        let seller_slug = normalize_catalog_slug(seller_public_slug);
        let id_slug = id.simple().to_string();
        let mut slug = format!("{seller_slug}-{title_slug}-{id_slug}");
        slug = normalize_catalog_slug(&slug);
        if slug.is_empty() {
            id.simple().to_string()
        } else {
            slug
        }
    }

    pub fn is_public_product(
        asset_approved: bool,
        asset_version_active: bool,
        listing_online: bool,
        active_sales_plan_count: i64,
        seller_active: bool,
        visibility_public: bool,
    ) -> bool {
        asset_approved
            && asset_version_active
            && listing_online
            && active_sales_plan_count > 0
            && seller_active
            && visibility_public
    }

    pub async fn search_public_products(
        &self,
        query: CatalogSearchQuery,
        tracking: CatalogTrackingContext,
    ) -> CatalogResult<CatalogSearchResponse> {
        let q = query.normalize(self.config.default_page_size, self.config.max_page_size);
        let cache_key = catalog_search_cache_key(&self.env, &q);
        if let Some(redis) = &self.redis
            && let Some(cached) = redis.get_string(&cache_key).await.ok().flatten()
            && let Ok(parsed) = serde_json::from_str::<CatalogSearchResponse>(&cached)
        {
            let _ = self.track_search_activity(&q, &parsed, &tracking).await;
            return Ok(parsed);
        }

        let response = self.search_engine.search(&self.pool, &q).await?;
        if let Some(redis) = &self.redis
            && let Ok(payload) = serde_json::to_string(&response)
        {
            let _ = redis
                .set_string_ex(
                    &cache_key,
                    &payload,
                    Duration::from_secs(self.config.cache.search_ttl_seconds),
                )
                .await;
        }
        let _ = self.track_search_activity(&q, &response, &tracking).await;
        Ok(response)
    }

    pub async fn get_public_facets(
        &self,
        query: CatalogSearchQuery,
    ) -> CatalogResult<CatalogFacets> {
        let q = query.normalize(self.config.default_page_size, self.config.max_page_size);
        let cache_key = catalog_facets_cache_key(&self.env, &q);
        if let Some(redis) = &self.redis
            && let Some(cached) = redis.get_string(&cache_key).await.ok().flatten()
            && let Ok(parsed) = serde_json::from_str::<CatalogFacets>(&cached)
        {
            return Ok(parsed);
        }

        let facets = load_facets(
            &self.pool,
            &q,
            &self.config.search.postgres_language,
            self.config.search.trigram_threshold,
        )
        .await?;
        if let Some(redis) = &self.redis
            && let Ok(payload) = serde_json::to_string(&facets)
        {
            let _ = redis
                .set_string_ex(
                    &cache_key,
                    &payload,
                    Duration::from_secs(self.config.cache.facets_ttl_seconds),
                )
                .await;
        }
        Ok(facets)
    }

    pub async fn get_public_product_by_slug(
        &self,
        slug: &str,
        tracking: CatalogTrackingContext,
    ) -> CatalogResult<CatalogProductDetail> {
        let cache_key = catalog_product_detail_cache_key(&self.env, slug);
        if let Some(redis) = &self.redis
            && let Some(cached) = redis.get_string(&cache_key).await.ok().flatten()
            && let Ok(parsed) = serde_json::from_str::<CatalogProductDetail>(&cached)
        {
            let _ = self
                .record_public_detail_view(parsed.product.id, &tracking)
                .await;
            return Ok(parsed);
        }

        let product = self
            .fetch_product_card_by_slug(slug)
            .await?
            .ok_or(CatalogError::PublicProductNotFound)?;
        let detail = self.fetch_product_detail(product).await?;
        if let Some(redis) = &self.redis
            && let Ok(payload) = serde_json::to_string(&detail)
        {
            let _ = redis
                .set_string_ex(
                    &cache_key,
                    &payload,
                    Duration::from_secs(self.config.cache.product_detail_ttl_seconds),
                )
                .await;
        }
        let _ = self
            .record_public_detail_view(detail.product.id, &tracking)
            .await;
        Ok(detail)
    }

    pub async fn list_public_categories(&self) -> CatalogResult<Vec<CatalogCategorySummary>> {
        let cache_key = catalog_categories_cache_key(&self.env);
        if let Some(redis) = &self.redis
            && let Some(cached) = redis.get_string(&cache_key).await.ok().flatten()
            && let Ok(parsed) = serde_json::from_str::<Vec<CatalogCategorySummary>>(&cached)
        {
            return Ok(parsed);
        }

        let rows = sqlx::query(
            r#"
            SELECT id, code, name, description, parent_id, sort_order, is_active
            FROM market_categories
            WHERE is_active = true
            ORDER BY sort_order ASC, name ASC
            "#,
        )
        .fetch_all(&self.pool)
        .await
        .map_err(map_db_error)?;
        let flat = rows
            .iter()
            .map(row_to_category_summary)
            .collect::<CatalogResult<Vec<_>>>()?;
        let tree = build_category_tree(flat);
        if let Some(redis) = &self.redis
            && let Ok(payload) = serde_json::to_string(&tree)
        {
            let _ = redis
                .set_string_ex(
                    &cache_key,
                    &payload,
                    Duration::from_secs(self.config.cache.categories_ttl_seconds),
                )
                .await;
        }
        Ok(tree)
    }

    pub async fn list_public_tags(
        &self,
        tag_type: Option<&str>,
    ) -> CatalogResult<Vec<CatalogTagSummary>> {
        let cache_key = catalog_tags_cache_key(&self.env, tag_type);
        if let Some(redis) = &self.redis
            && let Some(cached) = redis.get_string(&cache_key).await.ok().flatten()
            && let Ok(parsed) = serde_json::from_str::<Vec<CatalogTagSummary>>(&cached)
        {
            return Ok(parsed);
        }

        let rows = if let Some(tag_type) = tag_type.filter(|v| !v.trim().is_empty()) {
            sqlx::query(
                r#"
                SELECT id, slug, name, tag_type, usage_count, status
                FROM catalog_tags
                WHERE status = 'active' AND tag_type = $1
                ORDER BY usage_count DESC, name ASC
                "#,
            )
            .bind(tag_type)
            .fetch_all(&self.pool)
            .await
            .map_err(map_db_error)?
        } else {
            sqlx::query(
                r#"
                SELECT id, slug, name, tag_type, usage_count, status
                FROM catalog_tags
                WHERE status = 'active'
                ORDER BY usage_count DESC, name ASC
                "#,
            )
            .fetch_all(&self.pool)
            .await
            .map_err(map_db_error)?
        };
        let out = rows
            .iter()
            .map(row_to_tag_summary)
            .collect::<CatalogResult<Vec<_>>>()?;
        if let Some(redis) = &self.redis
            && let Ok(payload) = serde_json::to_string(&out)
        {
            let _ = redis
                .set_string_ex(
                    &cache_key,
                    &payload,
                    Duration::from_secs(self.config.cache.tags_ttl_seconds),
                )
                .await;
        }
        Ok(out)
    }

    pub async fn list_public_seller_profile(
        &self,
        seller_public_slug: &str,
    ) -> CatalogResult<CatalogSellerPublicProfile> {
        let cache_key = catalog_seller_cache_key(&self.env, seller_public_slug);
        if let Some(redis) = &self.redis
            && let Some(cached) = redis.get_string(&cache_key).await.ok().flatten()
            && let Ok(parsed) = serde_json::from_str::<CatalogSellerPublicProfile>(&cached)
        {
            return Ok(parsed);
        }
        let row = sqlx::query(
            r#"
            SELECT *
            FROM seller_public_profiles
            WHERE public_slug = $1
              AND status = 'active'
            LIMIT 1
            "#,
        )
        .bind(seller_public_slug)
        .fetch_optional(&self.pool)
        .await
        .map_err(map_db_error)?
        .ok_or(CatalogError::SellerProfileNotFound)?;
        let out = row_to_seller_public_profile(&row)?;
        if let Some(redis) = &self.redis
            && let Ok(payload) = serde_json::to_string(&out)
        {
            let _ = redis
                .set_string_ex(
                    &cache_key,
                    &payload,
                    Duration::from_secs(self.config.cache.seller_ttl_seconds),
                )
                .await;
        }
        Ok(out)
    }

    pub async fn get_or_create_seller_public_profile(
        &self,
        seller_id: Uuid,
    ) -> CatalogResult<CatalogSellerPublicProfile> {
        if let Some(profile) = self.fetch_seller_profile_by_id(seller_id).await? {
            return Ok(profile);
        }
        self.fetch_or_refresh_seller_profile(seller_id).await
    }

    pub async fn create_or_update_public_profile(
        &self,
        seller_id: Uuid,
        req: CatalogPublicProfileUpsertRequest,
    ) -> CatalogResult<CatalogSellerPublicProfile> {
        if req.public_slug.trim().is_empty() || req.display_name.trim().is_empty() {
            return Err(CatalogError::InvalidInput(
                "public_slug and display_name are required".to_string(),
            ));
        }
        let slug = normalize_catalog_slug(&req.public_slug);
        let mut tx = self.pool.begin().await.map_err(map_db_error)?;
        let row = sqlx::query(
            r#"
            INSERT INTO seller_public_profiles (
                id, seller_id, public_slug, display_name, avatar_url, bio, data_domains,
                published_product_count, total_sales_count, average_quality_score,
                chain_verified_product_count, trust_summary, status, created_at, updated_at
            ) VALUES (
                gen_random_uuid(), $1, $2, $3, $4, $5, $6, 0, 0, NULL, 0, '{}'::jsonb, 'active', NOW(), NOW()
            )
            ON CONFLICT (seller_id) DO UPDATE
            SET public_slug = EXCLUDED.public_slug,
                display_name = EXCLUDED.display_name,
                avatar_url = EXCLUDED.avatar_url,
                bio = EXCLUDED.bio,
                data_domains = EXCLUDED.data_domains,
                status = 'active',
                updated_at = NOW()
            RETURNING *
            "#,
        )
        .bind(seller_id)
        .bind(&slug)
        .bind(&req.display_name)
        .bind(&req.avatar_url)
        .bind(&req.bio)
        .bind(&req.data_domains)
        .fetch_one(&mut *tx)
        .await
        .map_err(map_db_error)?;

        let profile = row_to_seller_public_profile(&row)?;
        append_catalog_event(
            &self.pool,
            &self.env,
            &mut tx,
            "catalog.seller_profile.updated.v1",
            "catalog",
            profile.id,
            Some(seller_id),
            json!({
                "seller_id": seller_id,
                "public_slug": profile.public_slug,
            }),
        )
        .await?;
        tx.commit().await.map_err(map_db_error)?;
        self.invalidate_seller_cache(&profile.public_slug).await;
        Ok(profile)
    }

    pub async fn create_purchase_intent(
        &self,
        buyer_id: Uuid,
        product_slug: &str,
        req: CatalogPurchaseIntentRequest,
        request_id: Option<String>,
    ) -> CatalogResult<CatalogPurchaseIntentResponse> {
        let quantity = req.quantity.unwrap_or(1).max(1);
        let product = self
            .fetch_product_card_by_slug(product_slug)
            .await?
            .ok_or(CatalogError::PublicProductNotFound)?;
        let plan = self.fetch_sales_plan(req.sales_plan_id).await?;
        if plan.listing_id != product.listing_id {
            return Err(CatalogError::PurchasePlanProductMismatch);
        }
        self.validate_purchase_intent(&product, &plan, buyer_id, quantity)
            .await?;
        let _ = self
            .record_product_click(
                product.id,
                "sales_plan",
                &CatalogTrackingContext {
                    user_id: Some(buyer_id),
                    anonymous_id: None,
                    request_id: request_id.clone(),
                },
            )
            .await;
        let _ = self
            .record_product_click(
                product.id,
                "buy",
                &CatalogTrackingContext {
                    user_id: Some(buyer_id),
                    anonymous_id: None,
                    request_id,
                },
            )
            .await;
        let amount = Decimal::from_str_exact(&plan.price_amount)
            .map_err(|_| CatalogError::PriceAmountInvalid)?;
        let subtotal = amount * Decimal::from(quantity);
        let price_cents = decimal_amount_to_cents(amount)?;
        Ok(CatalogPurchaseIntentResponse {
            can_purchase: true,
            product_id: product.id,
            listing_id: plan.listing_id,
            sales_plan_id: plan.id,
            price_snapshot: CatalogPurchasePriceSnapshot {
                price_cents,
                price_amount: plan.price_amount.clone(),
                currency: plan.currency.clone(),
            },
            next: CatalogPurchaseIntentNext {
                create_order_endpoint: "/api/v1/orders".to_string(),
            },
            quantity,
            subtotal_amount: subtotal.round_dp(6).to_string(),
        })
    }

    pub async fn list_me_favorites(
        &self,
        user_id: Uuid,
    ) -> CatalogResult<Vec<CatalogFavoriteSummary>> {
        let rows = sqlx::query(
            r#"
            SELECT cp.*, sp.public_slug AS seller_public_slug, sp.display_name AS seller_display_name,
                   f.created_at AS favorited_at
            FROM catalog_favorites f
            JOIN catalog_products cp ON cp.id = f.product_id
            JOIN seller_public_profiles sp ON sp.seller_id = cp.seller_id
            WHERE f.user_id = $1
              AND cp.status = 'published'
              AND cp.visibility = 'public'
            ORDER BY f.created_at DESC
            "#,
        )
        .bind(user_id)
        .fetch_all(&self.pool)
        .await
        .map_err(map_db_error)?;

        rows.iter()
            .map(|row| {
                Ok(CatalogFavoriteSummary {
                    product: row_to_product_card(row)?,
                    favorited_at: row.try_get("favorited_at").map_err(map_db_error)?,
                })
            })
            .collect()
    }

    pub async fn add_me_favorite(
        &self,
        user_id: Uuid,
        product_id: Uuid,
    ) -> CatalogResult<CatalogFavoriteSummary> {
        let product_row = sqlx::query(
            r#"
            SELECT *
            FROM catalog_products
            WHERE id = $1
              AND status = 'published'
              AND visibility = 'public'
            LIMIT 1
            "#,
        )
        .bind(product_id)
        .fetch_optional(&self.pool)
        .await
        .map_err(map_db_error)?
        .ok_or(CatalogError::PublicProductNotFound)?;
        let product = row_to_product_card(&product_row)?;

        let row = sqlx::query(
            r#"
            INSERT INTO catalog_favorites (id, user_id, product_id, created_at, updated_at)
            VALUES (gen_random_uuid(), $1, $2, NOW(), NOW())
            ON CONFLICT (user_id, product_id) DO UPDATE
            SET updated_at = NOW()
            RETURNING created_at
            "#,
        )
        .bind(user_id)
        .bind(product_id)
        .fetch_one(&self.pool)
        .await
        .map_err(map_db_error)?;

        Ok(CatalogFavoriteSummary {
            product,
            favorited_at: row.try_get("created_at").map_err(map_db_error)?,
        })
    }

    pub async fn remove_me_favorite(&self, user_id: Uuid, product_id: Uuid) -> CatalogResult<()> {
        sqlx::query("DELETE FROM catalog_favorites WHERE user_id = $1 AND product_id = $2")
            .bind(user_id)
            .bind(product_id)
            .execute(&self.pool)
            .await
            .map_err(map_db_error)?;
        Ok(())
    }

    pub async fn list_me_recently_viewed(
        &self,
        user_id: Uuid,
    ) -> CatalogResult<Vec<CatalogRecentlyViewedSummary>> {
        let rows = sqlx::query(
            r#"
            SELECT cp.*, sp.public_slug AS seller_public_slug, sp.display_name AS seller_display_name,
                   rv.last_viewed_at
            FROM catalog_recently_viewed rv
            JOIN catalog_products cp ON cp.id = rv.product_id
            JOIN seller_public_profiles sp ON sp.seller_id = cp.seller_id
            WHERE rv.user_id = $1
              AND cp.status = 'published'
              AND cp.visibility = 'public'
            ORDER BY rv.last_viewed_at DESC
            LIMIT 100
            "#,
        )
        .bind(user_id)
        .fetch_all(&self.pool)
        .await
        .map_err(map_db_error)?;

        rows.iter()
            .map(|row| {
                Ok(CatalogRecentlyViewedSummary {
                    product: row_to_product_card(row)?,
                    viewed_at: row.try_get("last_viewed_at").map_err(map_db_error)?,
                })
            })
            .collect()
    }

    pub async fn list_seller_products(
        &self,
        seller_id: Uuid,
    ) -> CatalogResult<Vec<CatalogProductCard>> {
        let rows = sqlx::query(
            r#"
            SELECT cp.*
            FROM catalog_products cp
            WHERE cp.seller_id = $1
            ORDER BY cp.updated_at DESC
            "#,
        )
        .bind(seller_id)
        .fetch_all(&self.pool)
        .await
        .map_err(map_db_error)?;
        rows.iter()
            .map(row_to_product_card)
            .collect::<CatalogResult<Vec<_>>>()
    }

    pub async fn get_seller_product(
        &self,
        seller_id: Uuid,
        product_id: Uuid,
    ) -> CatalogResult<CatalogProductDetail> {
        let product = self
            .fetch_product_card_by_id(product_id)
            .await?
            .filter(|card| card.seller_id == seller_id)
            .ok_or(CatalogError::SellerProductNotFound)?;
        self.fetch_product_detail(product).await
    }

    pub async fn get_seller_metrics(
        &self,
        seller_id: Uuid,
        product_id: Uuid,
    ) -> CatalogResult<CatalogMarketplaceMetrics> {
        let product = self
            .fetch_product_card_by_id(product_id)
            .await?
            .filter(|card| card.seller_id == seller_id)
            .ok_or(CatalogError::SellerProductNotFound)?;
        self.recalculate_metrics(product.id, product.listing_id, product.asset_id)
            .await
    }

    pub async fn touch_metrics_last_ordered_for_listing(
        &self,
        listing_id: Uuid,
        ordered_at: OffsetDateTime,
    ) -> CatalogResult<()> {
        if !self.config.metrics_realtime_update_enabled {
            return Ok(());
        }
        self.upsert_metrics_last_ordered_for_listing(listing_id, ordered_at)
            .await
    }

    pub async fn refresh_index_for_product(
        &self,
        product_id: Uuid,
        reason: &str,
    ) -> CatalogResult<CatalogIndexJobSummary> {
        let row = self
            .enqueue_index_job(
                Some(product_id),
                "manual".to_string(),
                product_id,
                CatalogIndexJobType::UpsertProduct,
                reason,
            )
            .await?;
        self.invalidate_product_cache(product_id).await;
        Ok(row)
    }

    pub async fn hide_product(
        &self,
        product_id: Uuid,
        _req: CatalogHideProductRequest,
    ) -> CatalogResult<CatalogProductCard> {
        let mut tx = self.pool.begin().await.map_err(map_db_error)?;
        let row = sqlx::query(
            r#"
            UPDATE catalog_products
               SET status = 'hidden', updated_at = NOW()
             WHERE id = $1
         RETURNING *
            "#,
        )
        .bind(product_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(map_db_error)?;
        let product = row_to_product_card(&row)?;
        append_catalog_event(
            &self.pool,
            &self.env,
            &mut tx,
            "catalog.product.unpublished.v1",
            "catalog",
            product.id,
            Some(product.seller_id),
            json!({
                "product_id": product.id,
                "reason": "hidden",
            }),
        )
        .await?;
        tx.commit().await.map_err(map_db_error)?;
        self.invalidate_product_cache(product.id).await;
        Ok(product)
    }

    pub async fn restore_product(
        &self,
        product_id: Uuid,
        _req: CatalogRestoreProductRequest,
    ) -> CatalogResult<CatalogProductCard> {
        let mut tx = self.pool.begin().await.map_err(map_db_error)?;
        let row = sqlx::query(
            r#"
            UPDATE catalog_products
               SET status = 'published', updated_at = NOW()
             WHERE id = $1
         RETURNING *
            "#,
        )
        .bind(product_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(map_db_error)?;
        let product = row_to_product_card(&row)?;
        append_catalog_event(
            &self.pool,
            &self.env,
            &mut tx,
            "catalog.product.indexed.v1",
            "catalog",
            product.id,
            Some(product.seller_id),
            json!({
                "product_id": product.id,
                "status": "published",
            }),
        )
        .await?;
        tx.commit().await.map_err(map_db_error)?;
        self.invalidate_product_cache(product.id).await;
        Ok(product)
    }

    pub async fn list_index_jobs(
        &self,
        status: Option<String>,
    ) -> CatalogResult<Vec<CatalogIndexJobSummary>> {
        let rows = if let Some(status) = status {
            sqlx::query(
                r#"
                SELECT *
                  FROM catalog_index_jobs
                 WHERE status = $1
                 ORDER BY created_at DESC
                "#,
            )
            .bind(status)
            .fetch_all(&self.pool)
            .await
            .map_err(map_db_error)?
        } else {
            sqlx::query("SELECT * FROM catalog_index_jobs ORDER BY created_at DESC")
                .fetch_all(&self.pool)
                .await
                .map_err(map_db_error)?
        };
        rows.iter()
            .map(row_to_index_job)
            .collect::<CatalogResult<Vec<_>>>()
    }

    pub async fn retry_index_job(&self, job_id: Uuid) -> CatalogResult<CatalogIndexJobSummary> {
        let row = sqlx::query(
            r#"
            UPDATE catalog_index_jobs
               SET status = 'pending',
                   attempts = 0,
                   locked_by = NULL,
                   locked_until = NULL,
                   last_error = NULL,
                   scheduled_at = NOW(),
                   updated_at = NOW()
             WHERE id = $1
         RETURNING *
            "#,
        )
        .bind(job_id)
        .fetch_one(&self.pool)
        .await
        .map_err(map_db_error)?;
        row_to_index_job(&row)
    }

    pub async fn list_admin_products(
        &self,
        status: Option<String>,
    ) -> CatalogResult<Vec<CatalogProductCard>> {
        let rows = if let Some(status) = status {
            sqlx::query(
                r#"
                SELECT *
                  FROM catalog_products
                 WHERE status = $1
                 ORDER BY updated_at DESC
                "#,
            )
            .bind(status)
            .fetch_all(&self.pool)
            .await
            .map_err(map_db_error)?
        } else {
            sqlx::query("SELECT * FROM catalog_products ORDER BY updated_at DESC")
                .fetch_all(&self.pool)
                .await
                .map_err(map_db_error)?
        };
        rows.iter()
            .map(row_to_product_card)
            .collect::<CatalogResult<Vec<_>>>()
    }

    pub async fn get_admin_product(&self, product_id: Uuid) -> CatalogResult<CatalogProductDetail> {
        let product = self
            .fetch_product_card_by_id(product_id)
            .await?
            .ok_or(CatalogError::AdminProductNotFound)?;
        self.fetch_product_detail(product).await
    }

    pub async fn list_admin_curations(&self) -> CatalogResult<Vec<CatalogCurationSummary>> {
        let rows = sqlx::query("SELECT * FROM catalog_curations ORDER BY created_at DESC")
            .fetch_all(&self.pool)
            .await
            .map_err(map_db_error)?;
        rows.iter()
            .map(row_to_curation_summary)
            .collect::<CatalogResult<Vec<_>>>()
    }

    pub async fn upsert_category(
        &self,
        category_id: Option<Uuid>,
        code: String,
        name: String,
        description: Option<String>,
        parent_id: Option<Uuid>,
        sort_order: i32,
        is_active: bool,
    ) -> CatalogResult<CatalogCategorySummary> {
        let row = if let Some(id) = category_id {
            sqlx::query(
                r#"
                UPDATE market_categories
                   SET code = $2,
                       name = $3,
                       description = $4,
                       parent_id = $5,
                       sort_order = $6,
                       is_active = $7,
                       updated_at = NOW()
                 WHERE id = $1
             RETURNING id, code, name, description, parent_id, sort_order, is_active
                "#,
            )
            .bind(id)
            .bind(&code)
            .bind(&name)
            .bind(&description)
            .bind(parent_id)
            .bind(sort_order)
            .bind(is_active)
            .fetch_one(&self.pool)
            .await
            .map_err(map_db_error)?
        } else {
            sqlx::query(
                r#"
                INSERT INTO market_categories (
                    id, code, name, description, parent_id, sort_order, is_active, created_at, updated_at
                ) VALUES (gen_random_uuid(), $1, $2, $3, $4, $5, $6, NOW(), NOW())
                ON CONFLICT (code) DO UPDATE
                SET name = EXCLUDED.name,
                    description = EXCLUDED.description,
                    parent_id = EXCLUDED.parent_id,
                    sort_order = EXCLUDED.sort_order,
                    is_active = EXCLUDED.is_active,
                    updated_at = NOW()
             RETURNING id, code, name, description, parent_id, sort_order, is_active
                "#,
            )
            .bind(&code)
            .bind(&name)
            .bind(&description)
            .bind(parent_id)
            .bind(sort_order)
            .bind(is_active)
            .fetch_one(&self.pool)
            .await
            .map_err(map_db_error)?
        };
        let out = row_to_category_summary(&row)?;
        self.invalidate_categories_cache().await;
        append_catalog_outbox_event(
            &self.pool,
            &self.env,
            "catalog.category.updated.v1",
            "catalog",
            out.id,
            json!({
                "category_id": out.id,
                "code": out.code,
                "name": out.name,
                "is_active": out.is_active,
            }),
        )
        .await?;
        Ok(out)
    }

    pub async fn upsert_tag(
        &self,
        tag_id: Option<Uuid>,
        slug: String,
        name: String,
        tag_type: String,
        usage_count: i32,
        status: String,
    ) -> CatalogResult<CatalogTagSummary> {
        let row = if let Some(id) = tag_id {
            sqlx::query(
                r#"
                UPDATE catalog_tags
                   SET slug = $2,
                       name = $3,
                       tag_type = $4,
                       usage_count = $5,
                       status = $6,
                       updated_at = NOW()
                 WHERE id = $1
             RETURNING id, slug, name, tag_type, usage_count, status
                "#,
            )
            .bind(id)
            .bind(&slug)
            .bind(&name)
            .bind(&tag_type)
            .bind(usage_count)
            .bind(&status)
            .fetch_one(&self.pool)
            .await
            .map_err(map_db_error)?
        } else {
            sqlx::query(
                r#"
                INSERT INTO catalog_tags (
                    id, slug, name, tag_type, usage_count, status, created_at, updated_at
                ) VALUES (gen_random_uuid(), $1, $2, $3, $4, $5, NOW(), NOW())
                ON CONFLICT (slug) DO UPDATE
                SET name = EXCLUDED.name,
                    tag_type = EXCLUDED.tag_type,
                    usage_count = EXCLUDED.usage_count,
                    status = EXCLUDED.status,
                    updated_at = NOW()
             RETURNING id, slug, name, tag_type, usage_count, status
                "#,
            )
            .bind(&slug)
            .bind(&name)
            .bind(&tag_type)
            .bind(usage_count)
            .bind(&status)
            .fetch_one(&self.pool)
            .await
            .map_err(map_db_error)?
        };
        let out = row_to_tag_summary(&row)?;
        self.invalidate_tags_cache().await;
        append_catalog_outbox_event(
            &self.pool,
            &self.env,
            "catalog.tag.updated.v1",
            "catalog",
            out.id,
            json!({
                "tag_id": out.id,
                "slug": out.slug,
                "name": out.name,
                "tag_type": format!("{:?}", out.tag_type),
                "status": format!("{:?}", out.status),
            }),
        )
        .await?;
        Ok(out)
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn upsert_curation(
        &self,
        id: Option<Uuid>,
        curation_key: String,
        title: String,
        description: Option<String>,
        product_id: Uuid,
        sort_order: i32,
        status: String,
        starts_at: Option<OffsetDateTime>,
        ends_at: Option<OffsetDateTime>,
        created_by: Uuid,
    ) -> CatalogResult<CatalogCurationSummary> {
        let row = if let Some(id) = id {
            sqlx::query(
                r#"
                UPDATE catalog_curations
                   SET curation_key = $2,
                       title = $3,
                       description = $4,
                       product_id = $5,
                       sort_order = $6,
                       status = $7,
                       starts_at = $8,
                       ends_at = $9,
                       updated_at = NOW()
                 WHERE id = $1
             RETURNING *
                "#,
            )
            .bind(id)
            .bind(&curation_key)
            .bind(&title)
            .bind(&description)
            .bind(product_id)
            .bind(sort_order)
            .bind(&status)
            .bind(starts_at)
            .bind(ends_at)
            .fetch_one(&self.pool)
            .await
            .map_err(map_db_error)?
        } else {
            sqlx::query(
                r#"
                INSERT INTO catalog_curations (
                    id, curation_key, title, description, product_id, sort_order, status,
                    starts_at, ends_at, created_by, created_at, updated_at
                ) VALUES (gen_random_uuid(), $1, $2, $3, $4, $5, $6, $7, $8, $9, NOW(), NOW())
                ON CONFLICT (curation_key, product_id) DO UPDATE
                SET title = EXCLUDED.title,
                    description = EXCLUDED.description,
                    sort_order = EXCLUDED.sort_order,
                    status = EXCLUDED.status,
                    starts_at = EXCLUDED.starts_at,
                    ends_at = EXCLUDED.ends_at,
                    updated_at = NOW()
             RETURNING *
                "#,
            )
            .bind(&curation_key)
            .bind(&title)
            .bind(&description)
            .bind(product_id)
            .bind(sort_order)
            .bind(&status)
            .bind(starts_at)
            .bind(ends_at)
            .bind(created_by)
            .fetch_one(&self.pool)
            .await
            .map_err(map_db_error)?
        };
        row_to_curation_summary(&row)
    }

    pub async fn delete_curation(&self, curation_id: Uuid) -> CatalogResult<()> {
        sqlx::query("DELETE FROM catalog_curations WHERE id = $1")
            .bind(curation_id)
            .execute(&self.pool)
            .await
            .map_err(map_db_error)?;
        Ok(())
    }

    pub async fn enqueue_index_job(
        &self,
        product_id: Option<Uuid>,
        source_type: String,
        source_id: Uuid,
        job_type: CatalogIndexJobType,
        reason: &str,
    ) -> CatalogResult<CatalogIndexJobSummary> {
        let status = "pending".to_string();
        let job_type_str = job_type_as_str(job_type).to_string();
        let idempotency_key = build_catalog_index_job_idempotency_key(
            product_id,
            &source_type,
            source_id,
            &job_type_str,
            reason,
        );
        let row = sqlx::query(
            r#"
            INSERT INTO catalog_index_jobs (
                id, product_id, source_type, source_id, job_type, status, priority,
                idempotency_key, scheduled_at, locked_by, locked_until, attempts, max_attempts,
                last_error, created_at, updated_at
            ) VALUES (
                gen_random_uuid(), $1, $2, $3, $4, $5, 100, $6, NOW(), NULL, NULL, 0, $7, NULL, NOW(), NOW()
            )
            ON CONFLICT (idempotency_key) DO UPDATE
            SET scheduled_at = NOW(),
                status = 'pending',
                updated_at = NOW()
            RETURNING *
            "#,
        )
        .bind(product_id)
        .bind(&source_type)
        .bind(source_id)
        .bind(&job_type_str)
        .bind(status)
        .bind(idempotency_key)
        .bind(self.config.indexer.max_attempts as i32)
        .fetch_one(&self.pool)
        .await
        .map_err(map_db_error)?;
        let job = row_to_index_job(&row)?;
        append_catalog_outbox_event(
            &self.pool,
            &self.env,
            "catalog.product.index_requested.v1",
            "catalog",
            product_id.unwrap_or(source_id),
            json!({
                "product_id": product_id,
                "source_type": source_type,
                "source_id": source_id,
                "job_type": &job_type_str,
                "reason": reason,
            }),
        )
        .await?;
        Ok(job)
    }

    pub async fn process_index_jobs_once(&self) -> CatalogResult<usize> {
        if !self.config.indexer.enabled {
            return Ok(0);
        }
        let rows = self
            .claim_index_jobs(self.config.indexer.batch_size as i64)
            .await?;
        let mut processed = 0usize;
        for row in rows {
            let job = row_to_index_job(&row)?;
            match self.process_index_job(job.clone()).await {
                Ok(done) => {
                    if done {
                        processed += 1;
                    }
                }
                Err(err) => {
                    error!(job_id=%job.id, error=%format!("{err:?}"), "catalog index job failed");
                    let _ = self
                        .mark_index_job_failed(job.id, &format!("{err:?}"))
                        .await;
                }
            }
        }
        Ok(processed)
    }

    async fn process_index_job(&self, job: CatalogIndexJobSummary) -> CatalogResult<bool> {
        let product = if let Some(product_id) = job.product_id {
            self.fetch_product_card_by_id(product_id).await?
        } else {
            self.resolve_product_for_job(&job).await?
        };

        let product = if let Some(product) = product {
            product
        } else if let Some(seed) = self.seed_product_for_job(&job).await? {
            seed
        } else {
            self.mark_index_job_dead(job.id, "product not found")
                .await?;
            return Ok(false);
        };

        let publication = self.rebuild_product_projection(&product, &job).await?;
        self.invalidate_projection_caches(&product).await;
        self.emit_product_indexed_event(&product, &job, publication.publicly_visible)
            .await?;
        self.mark_index_job_completed(job.id).await?;
        Ok(true)
    }

    async fn rebuild_product_projection(
        &self,
        product: &CatalogProductCard,
        job: &CatalogIndexJobSummary,
    ) -> CatalogResult<CatalogProductProjectionResult> {
        let listing = self
            .fetch_listing(product.asset_id, product.asset_version_id)
            .await?;
        let sales_plans = self.fetch_sales_plans_for_listing(listing.id).await?;
        let seller_profile = self
            .fetch_or_refresh_seller_profile(product.seller_id)
            .await?;
        let quality_summary = self
            .fetch_quality_summary(product.asset_id, product.asset_version_id)
            .await?;
        let chain_summary = self
            .fetch_chain_summary(product.asset_id, product.asset_version_id)
            .await?;
        let metrics = self
            .recalculate_metrics(product.id, listing.id, product.asset_id)
            .await?;
        let public = Self::is_public_product(
            listing.asset_review_approved(),
            listing.asset_version_active(),
            listing.listing_online(),
            sales_plans
                .iter()
                .filter(|sp| sp.status == SalesPlanStatus::Active)
                .count() as i64,
            seller_profile.status == "active",
            listing.visibility == "public",
        );
        let status = derive_catalog_product_status(public, &listing.status);
        let slug = if product.public_slug.trim().is_empty() {
            Self::public_catalog_slug(&listing.title, &seller_profile.public_slug, product.id)
        } else {
            product.public_slug.clone()
        };
        let product_row = sqlx::query(
            r#"
            INSERT INTO catalog_products (
                id, asset_id, asset_version_id, listing_id, seller_id, public_slug, title, subtitle,
                summary, description, cover_image_url, status, visibility, review_status, asset_status,
                listing_status, data_domain, data_region, data_update_frequency, data_time_coverage,
                quality_score, quality_grade, quality_summary, chain_verified, chain_proof_summary,
                delivery_modes, min_price_cents, max_price_cents, currency, sales_plan_count,
                sample_available, preview_available, published_at, last_indexed_at, created_at, updated_at
            )
            VALUES (
                $1, $2, $3, $4, $5, $6, $7, $8,
                $9, $10, NULL, $11, $12, $13, $14,
                $15, $16, $17, $18, $19,
                $20, $21, $22, $23, $24,
                $25, $26, $27, $28, $29,
                $30, $31, COALESCE($32, NOW()), NOW(), NOW(), NOW()
            )
            ON CONFLICT (asset_id, listing_id) DO UPDATE
            SET public_slug = EXCLUDED.public_slug,
                title = EXCLUDED.title,
                subtitle = EXCLUDED.subtitle,
                summary = EXCLUDED.summary,
                description = EXCLUDED.description,
                status = EXCLUDED.status,
                visibility = EXCLUDED.visibility,
                review_status = EXCLUDED.review_status,
                asset_status = EXCLUDED.asset_status,
                listing_status = EXCLUDED.listing_status,
                data_domain = EXCLUDED.data_domain,
                data_region = EXCLUDED.data_region,
                data_update_frequency = EXCLUDED.data_update_frequency,
                data_time_coverage = EXCLUDED.data_time_coverage,
                quality_score = EXCLUDED.quality_score,
                quality_grade = EXCLUDED.quality_grade,
                quality_summary = EXCLUDED.quality_summary,
                chain_verified = EXCLUDED.chain_verified,
                chain_proof_summary = EXCLUDED.chain_proof_summary,
                delivery_modes = EXCLUDED.delivery_modes,
                min_price_cents = EXCLUDED.min_price_cents,
                max_price_cents = EXCLUDED.max_price_cents,
                currency = EXCLUDED.currency,
                sales_plan_count = EXCLUDED.sales_plan_count,
                sample_available = EXCLUDED.sample_available,
                preview_available = EXCLUDED.preview_available,
                published_at = COALESCE(catalog_products.published_at, EXCLUDED.published_at),
                last_indexed_at = NOW(),
                updated_at = NOW()
            RETURNING *
            "#,
        )
        .bind(product.id)
        .bind(product.asset_id)
        .bind(product.asset_version_id)
        .bind(listing.id)
        .bind(product.seller_id)
        .bind(slug)
        .bind(&listing.title)
        .bind(listing.description.clone())
        .bind(&listing.summary)
        .bind(listing.description.clone())
        .bind(catalog_product_status_as_str(status))
        .bind(if public { "public" } else { "private" })
        .bind(
            listing
                .asset_review_status
                .clone()
                .unwrap_or_else(|| listing.review_status.clone()),
        )
        .bind(
            listing
                .asset_status
                .clone()
                .unwrap_or_else(|| listing.status.clone()),
        )
        .bind(listing.status.clone())
        .bind(listing.data_domain.clone())
        .bind(listing.data_region.clone())
        .bind(listing.data_update_frequency.clone())
        .bind(listing.data_time_coverage.clone())
        .bind(listing.quality_score)
        .bind(listing.quality_grade.clone())
        .bind(quality_summary.clone())
        .bind(chain_summary.chain_verified)
        .bind(chain_summary.summary.clone())
        .bind(listing.delivery_modes.clone())
        .bind(listing.min_price_cents)
        .bind(listing.max_price_cents)
        .bind(listing.currency.clone())
        .bind(sales_plans.len() as i32)
        .bind(listing.sample_available)
        .bind(listing.preview_available)
        .bind(if public { Some(OffsetDateTime::now_utc()) } else { None })
        .fetch_one(&self.pool)
        .await
        .map_err(map_db_error)?;
        let updated_product = row_to_product_card(&product_row)?;
        self.sync_product_taxonomy(updated_product.id, listing.category_id, &listing.tags)
            .await?;
        self.rebuild_search_document(
            &updated_product,
            &listing,
            &sales_plans,
            &seller_profile,
            &quality_summary,
            &chain_summary,
            &metrics,
        )
        .await?;
        self.record_snapshot(
            &updated_product,
            &listing,
            &sales_plans,
            &quality_summary,
            &chain_summary,
            &seller_profile,
            job,
        )
        .await?;
        self.refresh_marketplace_metrics(&updated_product, &metrics)
            .await?;
        self.refresh_seller_profile_stats(updated_product.seller_id)
            .await?;
        Ok(CatalogProductProjectionResult {
            publicly_visible: public,
        })
    }

    async fn rebuild_search_document(
        &self,
        product: &CatalogProductCard,
        listing: &ListingContext,
        sales_plans: &[SalesPlanSummary],
        seller_profile: &CatalogSellerPublicProfile,
        quality_summary: &Value,
        chain_summary: &CatalogChainSummary,
        metrics: &CatalogMarketplaceMetrics,
    ) -> CatalogResult<()> {
        let preview_fields = if product.preview_available {
            self.fetch_schema_preview_fields(
                product.asset_id,
                product.asset_version_id,
                MAX_SEARCH_DATA_FIELDS,
            )
            .await?
        } else {
            Vec::new()
        };
        let data_fields = collect_search_data_fields(&preview_fields, MAX_SEARCH_DATA_FIELDS);
        let data_fields_text = data_fields.join(" ");
        let text = [
            product.title.clone(),
            product.subtitle.clone().unwrap_or_default(),
            product.summary.clone(),
            product.data_domain.clone().unwrap_or_default(),
            product.data_region.clone().unwrap_or_default(),
            seller_profile.display_name.clone(),
            listing.tags.join(" "),
            listing.delivery_modes.join(" "),
            data_fields_text,
        ]
        .join(" ")
        .trim()
        .to_string();
        let normalized_tags = listing
            .tags
            .iter()
            .map(|tag| normalize_catalog_slug(tag))
            .filter(|tag| !tag.is_empty())
            .collect::<Vec<_>>();
        let keywords = vec![
            product.title.clone(),
            product.data_domain.clone().unwrap_or_default(),
            product.data_region.clone().unwrap_or_default(),
            seller_profile.display_name.clone(),
        ];
        let category_ids = listing
            .category_id
            .into_iter()
            .map(|id| id.to_string())
            .collect::<Vec<_>>();
        let now = OffsetDateTime::now_utc();
        let freshness_ref_at = product
            .published_at
            .unwrap_or(listing.updated_at)
            .max(listing.updated_at);
        let freshness_half_life_hours = resolve_freshness_half_life_hours(
            &self.config.search.freshness,
            listing
                .data_update_frequency
                .as_deref()
                .or(product.data_update_frequency.as_deref()),
        );
        let freshness_score =
            compute_freshness_score(freshness_ref_at, freshness_half_life_hours, now);
        let document = json!({
            "title": product.title,
            "subtitle": product.subtitle,
            "summary": product.summary,
            "description": product.description.clone(),
            "seller_display_name": seller_profile.display_name,
            "keywords": keywords,
            "tags": normalized_tags.clone(),
            "categories": category_ids,
            "data_fields": data_fields.clone(),
            "delivery_modes": listing.delivery_modes.clone(),
            "quality_score": product.quality_score,
            "chain_verified": product.chain_verified,
            "min_price_cents": product.min_price_cents,
            "currency": product.currency,
            "popularity_score": metrics.popularity_score,
            "sales_score": metrics.order_count as f64,
            "freshness_score": freshness_score,
            "trust_score": metrics.trust_score,
            "freshness_ref_at": freshness_ref_at,
            "freshness_half_life_hours": freshness_half_life_hours,
            "search_text": text,
            "search_vector": text,
            "filter_document": json!({
                "category_ids": product.category_ids,
                "tag_slugs": product.tag_slugs,
                "seller_id": product.seller_id,
                "delivery_modes": product.delivery_modes,
                "quality_score": product.quality_score,
                "chain_verified": product.chain_verified,
                "sample_available": product.sample_available,
                "preview_available": product.preview_available,
                "data_region": product.data_region,
                "data_update_frequency": product.data_update_frequency,
            }),
            "sort_document": json!({
                "published_at": product.published_at,
                "price_cents": product.min_price_cents,
                "quality_score": product.quality_score,
                "popularity_score": metrics.popularity_score,
                "sales_score": metrics.order_count,
                "trust_score": metrics.trust_score,
                "freshness_score": freshness_score,
            }),
            "sales_plan_count": sales_plans.len(),
            "chain_summary": chain_summary.summary,
            "quality_summary": quality_summary,
        });

        sqlx::query(
            r#"
            INSERT INTO catalog_search_documents (
                id, catalog_product_id, title, subtitle, summary, description, seller_display_name,
                keywords, tags, categories, data_fields, delivery_modes, quality_score, chain_verified,
                min_price_cents, currency, popularity_score, sales_score, freshness_score, trust_score,
                freshness_ref_at, freshness_half_life_hours,
                search_text, search_vector, filter_document, sort_document, indexed_at, created_at, updated_at
            ) VALUES (
                gen_random_uuid(), $1, $2, $3, $4, $5, $6,
                $7, $8, $9, $10, $11, $12, $13,
                $14, $15, $16, $17, $18, $19,
                $20, $21,
                $22, to_tsvector($23::regconfig, $24), $25, $26, NOW(), NOW(), NOW()
            )
            ON CONFLICT (catalog_product_id) DO UPDATE
            SET title = EXCLUDED.title,
                subtitle = EXCLUDED.subtitle,
                summary = EXCLUDED.summary,
                description = EXCLUDED.description,
                seller_display_name = EXCLUDED.seller_display_name,
                keywords = EXCLUDED.keywords,
                tags = EXCLUDED.tags,
                categories = EXCLUDED.categories,
                data_fields = EXCLUDED.data_fields,
                delivery_modes = EXCLUDED.delivery_modes,
                quality_score = EXCLUDED.quality_score,
                chain_verified = EXCLUDED.chain_verified,
                min_price_cents = EXCLUDED.min_price_cents,
                currency = EXCLUDED.currency,
                popularity_score = EXCLUDED.popularity_score,
                sales_score = EXCLUDED.sales_score,
                freshness_score = EXCLUDED.freshness_score,
                trust_score = EXCLUDED.trust_score,
                freshness_ref_at = EXCLUDED.freshness_ref_at,
                freshness_half_life_hours = EXCLUDED.freshness_half_life_hours,
                search_text = EXCLUDED.search_text,
                search_vector = EXCLUDED.search_vector,
                filter_document = EXCLUDED.filter_document,
                sort_document = EXCLUDED.sort_document,
                indexed_at = NOW(),
                updated_at = NOW()
            "#,
        )
        .bind(product.id)
        .bind(&product.title)
        .bind(&product.subtitle)
        .bind(&product.summary)
        .bind(product.description.clone())
        .bind(&seller_profile.display_name)
        .bind(&keywords)
        .bind(&normalized_tags)
        .bind(&category_ids)
        .bind(Vec::<String>::new())
        .bind(&listing.delivery_modes)
        .bind(product.quality_score.and_then(Decimal::from_f64_retain))
        .bind(product.chain_verified)
        .bind(product.min_price_cents)
        .bind(&product.currency)
        .bind(metrics.popularity_score)
        .bind(metrics.order_count as f64)
        .bind(freshness_score)
        .bind(metrics.trust_score)
        .bind(freshness_ref_at)
        .bind(i32::try_from(freshness_half_life_hours).unwrap_or(168))
        .bind(&text)
        .bind(&self.config.search.postgres_language)
        .bind(&text)
        .bind(document.get("filter_document").cloned().unwrap_or_default())
        .bind(document.get("sort_document").cloned().unwrap_or_default())
        .execute(&self.pool)
        .await
        .map_err(map_db_error)?;
        append_catalog_outbox_event(
            &self.pool,
            &self.env,
            "catalog.search_document.updated.v1",
            "catalog",
            product.id,
            json!({
                "product_id": product.id,
                "listing_id": product.listing_id,
                "seller_id": product.seller_id,
            }),
        )
        .await?;
        Ok(())
    }

    async fn record_snapshot(
        &self,
        product: &CatalogProductCard,
        listing: &ListingContext,
        sales_plans: &[SalesPlanSummary],
        quality_summary: &Value,
        chain_summary: &CatalogChainSummary,
        seller_profile: &CatalogSellerPublicProfile,
        job: &CatalogIndexJobSummary,
    ) -> CatalogResult<()> {
        let version = sqlx::query_scalar::<_, i32>(
            "SELECT COALESCE(MAX(snapshot_version), 0) + 1 FROM catalog_product_snapshots WHERE catalog_product_id = $1",
        )
        .bind(product.id)
        .fetch_one(&self.pool)
        .await
        .map_err(map_db_error)?;
        sqlx::query(
            r#"
            INSERT INTO catalog_product_snapshots (
                id, catalog_product_id, snapshot_version, snapshot_reason, product_snapshot,
                sales_plans_snapshot, quality_snapshot, chain_snapshot, seller_snapshot,
                created_at, updated_at
            ) VALUES (
                gen_random_uuid(), $1, $2, $3, $4, $5, $6, $7, $8, NOW(), NOW()
            )
            "#,
        )
        .bind(product.id)
        .bind(version)
        .bind(snapshot_reason_for_job(job, listing))
        .bind(serde_json::to_value(product).map_err(|_| CatalogError::SerializationFailed)?)
        .bind(serde_json::to_value(sales_plans).map_err(|_| CatalogError::SerializationFailed)?)
        .bind(quality_summary)
        .bind(&chain_summary.summary)
        .bind(serde_json::to_value(seller_profile).map_err(|_| CatalogError::SerializationFailed)?)
        .execute(&self.pool)
        .await
        .map_err(map_db_error)?;
        Ok(())
    }

    async fn refresh_marketplace_metrics(
        &self,
        product: &CatalogProductCard,
        metrics: &CatalogMarketplaceMetrics,
    ) -> CatalogResult<()> {
        sqlx::query(
            r#"
            INSERT INTO marketplace_metrics (
                id, product_id, view_count, click_count, favorite_count, order_count,
                paid_order_count, download_delivery_count, api_call_count, last_viewed_at,
                last_ordered_at, popularity_score, conversion_score, trust_score,
                created_at, updated_at
            ) VALUES (
                gen_random_uuid(), $1, $2, $3, $4, $5,
                $6, $7, $8, $9, $10, $11, $12, $13, NOW(), NOW()
            )
            ON CONFLICT (product_id) DO UPDATE
            SET view_count = EXCLUDED.view_count,
                click_count = EXCLUDED.click_count,
                favorite_count = EXCLUDED.favorite_count,
                order_count = EXCLUDED.order_count,
                paid_order_count = EXCLUDED.paid_order_count,
                download_delivery_count = EXCLUDED.download_delivery_count,
                api_call_count = EXCLUDED.api_call_count,
                last_viewed_at = EXCLUDED.last_viewed_at,
                last_ordered_at = EXCLUDED.last_ordered_at,
                popularity_score = EXCLUDED.popularity_score,
                conversion_score = EXCLUDED.conversion_score,
                trust_score = EXCLUDED.trust_score,
                updated_at = NOW()
            "#,
        )
        .bind(product.id)
        .bind(metrics.view_count)
        .bind(metrics.click_count)
        .bind(metrics.favorite_count)
        .bind(metrics.order_count)
        .bind(metrics.paid_order_count)
        .bind(metrics.download_delivery_count)
        .bind(metrics.api_call_count)
        .bind(metrics.last_viewed_at)
        .bind(metrics.last_ordered_at)
        .bind(metrics.popularity_score)
        .bind(metrics.conversion_score)
        .bind(metrics.trust_score)
        .execute(&self.pool)
        .await
        .map_err(map_db_error)?;
        append_catalog_outbox_event(
            &self.pool,
            &self.env,
            "catalog.metrics.updated.v1",
            "catalog",
            product.id,
            json!({
                "product_id": product.id,
                "view_count": metrics.view_count,
                "click_count": metrics.click_count,
                "order_count": metrics.order_count,
                "paid_order_count": metrics.paid_order_count,
                "trust_score": metrics.trust_score,
            }),
        )
        .await?;
        Ok(())
    }

    async fn refresh_seller_profile_stats(&self, seller_id: Uuid) -> CatalogResult<()> {
        let row = sqlx::query(
            r#"
            SELECT
              COUNT(1)::int AS published_product_count,
              COALESCE(SUM(mm.paid_order_count), 0)::bigint AS total_sales_count,
              AVG(cp.quality_score)::float8 AS average_quality_score,
              COUNT(1) FILTER (WHERE cp.chain_verified = true)::int AS chain_verified_product_count,
              jsonb_build_object(
                'published_products', COUNT(1)::int,
                'paid_orders', COALESCE(SUM(mm.paid_order_count), 0)::bigint,
                'verified_products', COUNT(1) FILTER (WHERE cp.chain_verified = true)::int
              ) AS trust_summary
            FROM catalog_products cp
            LEFT JOIN marketplace_metrics mm ON mm.product_id = cp.id
            WHERE cp.seller_id = $1
              AND cp.status = 'published'
            "#,
        )
        .bind(seller_id)
        .fetch_one(&self.pool)
        .await
        .map_err(map_db_error)?;
        let published_product_count: i32 =
            row.try_get("published_product_count").unwrap_or_default();
        let total_sales_count: i64 = row.try_get("total_sales_count").unwrap_or_default();
        let average_quality_score: Option<f64> = row.try_get("average_quality_score").ok();
        let chain_verified_product_count: i32 = row
            .try_get("chain_verified_product_count")
            .unwrap_or_default();
        let trust_summary: Value = row.try_get("trust_summary").unwrap_or_else(|_| json!({}));
        sqlx::query(
            r#"
            UPDATE seller_public_profiles
               SET published_product_count = $2,
                   total_sales_count = $3,
                   average_quality_score = $4,
                   chain_verified_product_count = $5,
                   trust_summary = $6,
                   updated_at = NOW()
             WHERE seller_id = $1
            "#,
        )
        .bind(seller_id)
        .bind(published_product_count)
        .bind(total_sales_count)
        .bind(average_quality_score)
        .bind(chain_verified_product_count)
        .bind(trust_summary)
        .execute(&self.pool)
        .await
        .map_err(map_db_error)?;
        Ok(())
    }

    async fn sync_product_taxonomy(
        &self,
        product_id: Uuid,
        category_id: Option<Uuid>,
        tags: &[String],
    ) -> CatalogResult<()> {
        let existing_tag_ids: Vec<Uuid> =
            sqlx::query_scalar("SELECT tag_id FROM catalog_product_tags WHERE product_id = $1")
                .bind(product_id)
                .fetch_all(&self.pool)
                .await
                .map_err(map_db_error)?;
        sqlx::query("DELETE FROM catalog_product_categories WHERE product_id = $1")
            .bind(product_id)
            .execute(&self.pool)
            .await
            .map_err(map_db_error)?;
        if let Some(category_id) = category_id {
            sqlx::query(
                r#"
                INSERT INTO catalog_product_categories (
                    product_id, category_id, is_primary, created_at, updated_at
                ) VALUES ($1, $2, true, NOW(), NOW())
                ON CONFLICT (product_id, category_id) DO UPDATE
                SET is_primary = EXCLUDED.is_primary,
                    updated_at = NOW()
                "#,
            )
            .bind(product_id)
            .bind(category_id)
            .execute(&self.pool)
            .await
            .map_err(map_db_error)?;
        }

        sqlx::query("DELETE FROM catalog_product_tags WHERE product_id = $1")
            .bind(product_id)
            .execute(&self.pool)
            .await
            .map_err(map_db_error)?;
        let mut affected_tag_ids = existing_tag_ids;
        for tag in tags
            .iter()
            .map(|tag| normalize_catalog_slug(tag))
            .filter(|tag| !tag.is_empty())
        {
            let tag_row = sqlx::query(
                r#"
                INSERT INTO catalog_tags (
                    id, slug, name, tag_type, usage_count, status, created_at, updated_at
                ) VALUES (gen_random_uuid(), $1, $2, 'custom', 1, 'active', NOW(), NOW())
                ON CONFLICT (slug) DO UPDATE
                SET name = EXCLUDED.name,
                    status = 'active',
                    updated_at = NOW()
                RETURNING id
                "#,
            )
            .bind(&tag)
            .bind(tag.replace('-', " "))
            .fetch_one(&self.pool)
            .await
            .map_err(map_db_error)?;
            let tag_id: Uuid = tag_row.try_get("id").map_err(map_db_error)?;
            sqlx::query(
                r#"
                INSERT INTO catalog_product_tags (
                    product_id, tag_id, source, created_at, updated_at
                ) VALUES ($1, $2, 'seller', NOW(), NOW())
                ON CONFLICT (product_id, tag_id) DO UPDATE
                SET source = EXCLUDED.source,
                    updated_at = NOW()
                "#,
            )
            .bind(product_id)
            .bind(tag_id)
            .execute(&self.pool)
            .await
            .map_err(map_db_error)?;
            affected_tag_ids.push(tag_id);
        }
        affected_tag_ids.sort_unstable();
        affected_tag_ids.dedup();
        for tag_id in affected_tag_ids {
            let usage_count: i64 = sqlx::query_scalar(
                "SELECT COUNT(1)::bigint FROM catalog_product_tags WHERE tag_id = $1",
            )
            .bind(tag_id)
            .fetch_one(&self.pool)
            .await
            .map_err(map_db_error)?;
            sqlx::query(
                "UPDATE catalog_tags SET usage_count = $2, updated_at = NOW() WHERE id = $1",
            )
            .bind(tag_id)
            .bind(usage_count as i32)
            .execute(&self.pool)
            .await
            .map_err(map_db_error)?;
        }
        Ok(())
    }

    async fn invalidate_projection_caches(&self, product: &CatalogProductCard) {
        self.invalidate_product_cache(product.id).await;
        if let Ok(Some(profile)) = self.fetch_seller_profile_by_id(product.seller_id).await {
            self.invalidate_seller_cache(&profile.public_slug).await;
        }
        self.invalidate_search_cache().await;
        self.invalidate_categories_cache().await;
        self.invalidate_tags_cache().await;
        let _ = append_catalog_outbox_event(
            &self.pool,
            &self.env,
            "catalog.cache.invalidated.v1",
            "catalog",
            product.id,
            json!({
                "product_id": product.id,
                "seller_id": product.seller_id,
            }),
        )
        .await;
    }

    async fn invalidate_product_cache(&self, product_id: Uuid) {
        if let Some(redis) = &self.redis {
            let _ = redis
                .cleanup_runtime_keys(&[
                    &format!("hermes:{}:catalog:product_detail:*", self.env),
                    &format!("hermes:{}:catalog:search:*", self.env),
                    &format!("hermes:{}:catalog:facets:*", self.env),
                    &format!("hermes:{}:catalog:seller:*", self.env),
                    &format!("hermes:{}:catalog:trending:*", self.env),
                ])
                .await;
            let _ = redis
                .del(&catalog_product_detail_cache_key_by_product_id(
                    &self.env, product_id,
                ))
                .await;
        }
    }

    async fn invalidate_seller_cache(&self, seller_public_slug: &str) {
        if let Some(redis) = &self.redis {
            let _ = redis
                .del(&catalog_seller_cache_key(&self.env, seller_public_slug))
                .await;
        }
    }

    async fn invalidate_search_cache(&self) {
        if let Some(redis) = &self.redis {
            let _ = redis
                .cleanup_runtime_keys(&[&format!("hermes:{}:catalog:search:*", self.env)])
                .await;
            let _ = redis
                .cleanup_runtime_keys(&[&format!("hermes:{}:catalog:facets:*", self.env)])
                .await;
        }
    }

    async fn invalidate_categories_cache(&self) {
        if let Some(redis) = &self.redis {
            let _ = redis.del(&catalog_categories_cache_key(&self.env)).await;
        }
    }

    async fn invalidate_tags_cache(&self) {
        if let Some(redis) = &self.redis {
            let _ = redis
                .cleanup_runtime_keys(&[&format!("hermes:{}:catalog:tags:popular*", self.env)])
                .await;
        }
    }

    async fn emit_product_indexed_event(
        &self,
        product: &CatalogProductCard,
        job: &CatalogIndexJobSummary,
        publicly_visible: bool,
    ) -> CatalogResult<()> {
        append_catalog_outbox_event(
            &self.pool,
            &self.env,
            "catalog.product.indexed.v1",
            "catalog",
            product.id,
            json!({
                "product_id": product.id,
                "listing_id": product.listing_id,
                "seller_id": product.seller_id,
                "status": if publicly_visible { "published" } else { "hidden" },
                "job_id": job.id,
                "job_type": job.job_type,
            }),
        )
        .await?;
        info!(product_id=%product.id, job_id=%job.id, visible=publicly_visible, "catalog product indexed");
        Ok(())
    }

    async fn mark_index_job_completed(&self, job_id: Uuid) -> CatalogResult<()> {
        sqlx::query(
            "UPDATE catalog_index_jobs SET status='completed', locked_by=NULL, locked_until=NULL, last_error=NULL, updated_at=NOW() WHERE id=$1",
        )
        .bind(job_id)
        .execute(&self.pool)
        .await
        .map_err(map_db_error)?;
        Ok(())
    }

    async fn mark_index_job_dead(&self, job_id: Uuid, reason: &str) -> CatalogResult<()> {
        sqlx::query(
            "UPDATE catalog_index_jobs SET status='dead', locked_by=NULL, locked_until=NULL, last_error=$2, updated_at=NOW() WHERE id=$1",
        )
        .bind(job_id)
        .bind(reason)
        .execute(&self.pool)
        .await
        .map_err(map_db_error)?;
        Ok(())
    }

    async fn mark_index_job_failed(&self, job_id: Uuid, reason: &str) -> CatalogResult<()> {
        sqlx::query(
            "UPDATE catalog_index_jobs SET status='failed', locked_by=NULL, locked_until=NULL, last_error=$2, updated_at=NOW() WHERE id=$1",
        )
        .bind(job_id)
        .bind(reason)
        .execute(&self.pool)
        .await
        .map_err(map_db_error)?;
        Ok(())
    }

    async fn claim_index_jobs(&self, batch_size: i64) -> CatalogResult<Vec<PgRow>> {
        let rows = sqlx::query(CLAIM_INDEX_JOBS_SQL)
            .bind(batch_size)
            .bind(format!("{}-worker", self.config.indexer.worker_id_prefix))
            .bind(self.config.indexer.lock_seconds as i64)
            .fetch_all(&self.pool)
            .await
            .map_err(map_db_error)?;
        Ok(rows)
    }

    async fn fetch_product_card_by_slug(
        &self,
        slug: &str,
    ) -> CatalogResult<Option<CatalogProductCard>> {
        let row = sqlx::query(
            "SELECT * FROM catalog_products WHERE public_slug = $1 AND status = 'published' AND visibility = 'public' LIMIT 1",
        )
            .bind(slug)
            .fetch_optional(&self.pool)
            .await
            .map_err(map_db_error)?;
        row.as_ref().map(row_to_product_card).transpose()
    }

    async fn fetch_product_card_by_id(
        &self,
        product_id: Uuid,
    ) -> CatalogResult<Option<CatalogProductCard>> {
        let row = sqlx::query("SELECT * FROM catalog_products WHERE id = $1 LIMIT 1")
            .bind(product_id)
            .fetch_optional(&self.pool)
            .await
            .map_err(map_db_error)?;
        row.as_ref().map(row_to_product_card).transpose()
    }

    async fn resolve_product_for_job(
        &self,
        job: &CatalogIndexJobSummary,
    ) -> CatalogResult<Option<CatalogProductCard>> {
        let row = match job.source_type.as_str() {
            "listing" => {
                sqlx::query("SELECT * FROM catalog_products WHERE listing_id = $1 LIMIT 1")
                    .bind(job.source_id)
                    .fetch_optional(&self.pool)
                    .await
                    .map_err(map_db_error)?
            }
            "sales_plan" => {
                sqlx::query(
                    r#"
                    SELECT cp.*
                    FROM catalog_products cp
                    JOIN sales_plans sp ON sp.listing_id = cp.listing_id
                    WHERE sp.id = $1
                    LIMIT 1
                    "#,
                )
                .bind(job.source_id)
                .fetch_optional(&self.pool)
                .await
                .map_err(map_db_error)?
            }
            "asset_version" => {
                sqlx::query("SELECT * FROM catalog_products WHERE asset_version_id = $1 LIMIT 1")
                    .bind(job.source_id)
                    .fetch_optional(&self.pool)
                    .await
                    .map_err(map_db_error)?
            }
            "asset" => {
                sqlx::query("SELECT * FROM catalog_products WHERE asset_id = $1 LIMIT 1")
                    .bind(job.source_id)
                    .fetch_optional(&self.pool)
                    .await
                    .map_err(map_db_error)?
            }
            "seller_profile" => {
                sqlx::query("SELECT * FROM catalog_products WHERE seller_id = $1 LIMIT 1")
                    .bind(job.source_id)
                    .fetch_optional(&self.pool)
                    .await
                    .map_err(map_db_error)?
            }
            "chain_anchor" => {
                sqlx::query(
                    r#"
                    SELECT cp.*
                    FROM catalog_products cp
                    JOIN chain_anchors ca
                      ON (ca.subject_type = 'data_asset' AND ca.subject_id = cp.asset_id)
                      OR (ca.subject_type = 'data_asset_version' AND ca.subject_id = cp.asset_version_id)
                    WHERE ca.id = $1
                    LIMIT 1
                    "#,
                )
                .bind(job.source_id)
                .fetch_optional(&self.pool)
                .await
                .map_err(map_db_error)?
            }
            _ => None,
        };
        row.as_ref().map(row_to_product_card).transpose()
    }

    async fn seed_product_for_job(
        &self,
        job: &CatalogIndexJobSummary,
    ) -> CatalogResult<Option<CatalogProductCard>> {
        let row = match job.source_type.as_str() {
            "listing" => {
                sqlx::query("SELECT * FROM listings WHERE id = $1 LIMIT 1")
                    .bind(job.source_id)
                    .fetch_optional(&self.pool)
                    .await
                    .map_err(map_db_error)?
            }
            "sales_plan" => {
                sqlx::query(
                    r#"
                    SELECT l.*
                    FROM listings l
                    JOIN sales_plans sp ON sp.listing_id = l.id
                    WHERE sp.id = $1
                    LIMIT 1
                    "#,
                )
                .bind(job.source_id)
                .fetch_optional(&self.pool)
                .await
                .map_err(map_db_error)?
            }
            "asset_version" => {
                sqlx::query(
                    r#"
                    SELECT *
                    FROM listings
                    WHERE asset_version_id = $1
                    ORDER BY created_at DESC
                    LIMIT 1
                    "#,
                )
                .bind(job.source_id)
                .fetch_optional(&self.pool)
                .await
                .map_err(map_db_error)?
            }
            "asset" | "quality_profile" => {
                sqlx::query(
                    r#"
                    SELECT *
                    FROM listings
                    WHERE asset_id = $1
                    ORDER BY created_at DESC
                    LIMIT 1
                    "#,
                )
                .bind(job.source_id)
                .fetch_optional(&self.pool)
                .await
                .map_err(map_db_error)?
            }
            "seller_profile" => {
                sqlx::query(
                    r#"
                    SELECT *
                    FROM listings
                    WHERE seller_id = $1
                    ORDER BY created_at DESC
                    LIMIT 1
                    "#,
                )
                .bind(job.source_id)
                .fetch_optional(&self.pool)
                .await
                .map_err(map_db_error)?
            }
            "chain_anchor" => {
                sqlx::query(
                    r#"
                    SELECT l.*
                    FROM listings l
                    JOIN chain_anchors ca
                      ON (ca.subject_type = 'data_asset' AND ca.subject_id = l.asset_id)
                      OR (ca.subject_type = 'data_asset_version' AND ca.subject_id = l.asset_version_id)
                    WHERE ca.id = $1
                    ORDER BY l.created_at DESC
                    LIMIT 1
                    "#,
                )
                .bind(job.source_id)
                .fetch_optional(&self.pool)
                .await
                .map_err(map_db_error)?
            }
            _ => None,
        };
        let Some(row) = row else {
            return Ok(None);
        };

        let listing_id: Uuid = row.try_get("id").map_err(map_db_error)?;
        let seller_id: Uuid = row.try_get("seller_id").map_err(map_db_error)?;
        let asset_id: Uuid = row.try_get("asset_id").map_err(map_db_error)?;
        let asset_version_id: Option<Uuid> = row.try_get("asset_version_id").ok();
        let title: String = row.try_get("title").map_err(map_db_error)?;
        let summary: String = row.try_get("summary").unwrap_or_default();
        let description: Option<String> = row.try_get("description").ok();
        let published_at: Option<OffsetDateTime> = row.try_get("published_at").ok();

        Ok(Some(CatalogProductCard {
            id: Uuid::now_v7(),
            listing_id,
            public_slug: String::new(),
            title,
            subtitle: None,
            summary,
            description,
            seller_id,
            seller_public_slug: None,
            seller_display_name: None,
            asset_id,
            asset_version_id,
            category_ids: Vec::new(),
            tag_slugs: Vec::new(),
            delivery_modes: Vec::new(),
            data_domain: None,
            data_region: None,
            data_update_frequency: None,
            quality_score: None,
            quality_grade: None,
            chain_verified: false,
            sample_available: false,
            preview_available: false,
            min_price_cents: None,
            max_price_cents: None,
            currency: "CNY".to_string(),
            sales_plan_count: 0,
            popularity_score: 0.0,
            sales_score: 0.0,
            trust_score: 0.0,
            published_at,
        }))
    }

    async fn fetch_product_detail(
        &self,
        product: CatalogProductCard,
    ) -> CatalogResult<CatalogProductDetail> {
        let sales_plans = self
            .fetch_sales_plans_for_listing(product.listing_id)
            .await?;
        let preview = self
            .fetch_preview_summary(
                product.asset_id,
                product.asset_version_id,
                product.sample_available,
                product.preview_available,
            )
            .await?;
        let seller_profile = self.fetch_seller_profile_by_id(product.seller_id).await?;
        let metrics = self.fetch_marketplace_metrics(product.id).await?;
        let quality_summary = self
            .fetch_quality_summary(product.asset_id, product.asset_version_id)
            .await?;
        let chain_summary = self
            .fetch_chain_summary(product.asset_id, product.asset_version_id)
            .await?;
        Ok(CatalogProductDetail {
            description: product.description.clone(),
            product,
            quality_summary,
            chain_proof_summary: chain_summary.summary,
            preview,
            seller_profile,
            sales_plans,
            metrics,
        })
    }

    async fn fetch_seller_profile_by_id(
        &self,
        seller_id: Uuid,
    ) -> CatalogResult<Option<CatalogSellerPublicProfile>> {
        let row = sqlx::query("SELECT * FROM seller_public_profiles WHERE seller_id = $1 LIMIT 1")
            .bind(seller_id)
            .fetch_optional(&self.pool)
            .await
            .map_err(map_db_error)?;
        row.as_ref().map(row_to_seller_public_profile).transpose()
    }

    async fn fetch_or_refresh_seller_profile(
        &self,
        seller_id: Uuid,
    ) -> CatalogResult<CatalogSellerPublicProfile> {
        if let Some(profile) = self.fetch_seller_profile_by_id(seller_id).await? {
            return Ok(profile);
        }
        let row = sqlx::query(
            r#"
            INSERT INTO seller_public_profiles (
                id, seller_id, public_slug, display_name, avatar_url, bio, data_domains,
                published_product_count, total_sales_count, average_quality_score,
                chain_verified_product_count, trust_summary, status, created_at, updated_at
            )
            SELECT
                gen_random_uuid(),
                u.id,
                lower(replace(u.username, '_', '-')),
                COALESCE(NULLIF(u.display_name, ''), u.username),
                NULL,
                NULL,
                '{}'::text[],
                0,
                0,
                NULL,
                0,
                '{}'::jsonb,
                'active',
                NOW(),
                NOW()
            FROM users u
            WHERE u.id = $1
            ON CONFLICT (seller_id) DO UPDATE
            SET display_name = EXCLUDED.display_name,
                updated_at = NOW()
            RETURNING *
            "#,
        )
        .bind(seller_id)
        .fetch_one(&self.pool)
        .await
        .map_err(map_db_error)?;
        row_to_seller_public_profile(&row)
    }

    async fn fetch_sales_plans_for_listing(
        &self,
        listing_id: Uuid,
    ) -> CatalogResult<Vec<SalesPlanSummary>> {
        let rows = sqlx::query(
            r#"
            SELECT sp.*,
                   sp.status::text AS status_text,
                   sp.billing_model::text AS billing_model_text,
                   sp.license_scope::text AS license_scope_text,
                   sp.delivery_mode::text AS delivery_mode_text,
                   spv.id AS active_version_id
            FROM sales_plans sp
            LEFT JOIN sales_plan_versions spv
              ON spv.sales_plan_id = sp.id
             AND spv.version_no = sp.active_version_no
            WHERE sp.listing_id = $1
              AND sp.status = 'active'
            ORDER BY sp.created_at DESC
            "#,
        )
        .bind(listing_id)
        .fetch_all(&self.pool)
        .await
        .map_err(map_db_error)?;
        rows.iter()
            .map(row_to_sales_plan_summary)
            .collect::<CatalogResult<Vec<_>>>()
    }

    async fn fetch_sales_plan(&self, sales_plan_id: Uuid) -> CatalogResult<SalesPlanSummary> {
        let row = sqlx::query(
            r#"
            SELECT sp.*,
                   sp.status::text AS status_text,
                   sp.billing_model::text AS billing_model_text,
                   sp.license_scope::text AS license_scope_text,
                   sp.delivery_mode::text AS delivery_mode_text,
                   spv.id AS active_version_id
            FROM sales_plans sp
            LEFT JOIN sales_plan_versions spv
              ON spv.sales_plan_id = sp.id
             AND spv.version_no = sp.active_version_no
            WHERE sp.id = $1
            LIMIT 1
            "#,
        )
        .bind(sales_plan_id)
        .fetch_optional(&self.pool)
        .await
        .map_err(map_db_error)?
        .ok_or(CatalogError::SalesPlanNotFound)?;
        row_to_sales_plan_summary(&row)
    }

    async fn fetch_listing(
        &self,
        asset_id: Uuid,
        asset_version_id: Option<Uuid>,
    ) -> CatalogResult<ListingContext> {
        let row = if let Some(asset_version_id) = asset_version_id {
            sqlx::query(
                r#"
                SELECT l.*, l.visibility::text AS visibility_text, l.status::text AS status_text,
                       a.review_status AS asset_review_status, a.status AS asset_status,
                       v.status AS asset_version_status, EXISTS(
                    SELECT 1 FROM sales_plans sp
                     WHERE sp.listing_id = l.id AND sp.status = 'active'
                ) AS active_sales_plan_exists
                FROM listings l
                JOIN data_assets a ON a.id = l.asset_id
                JOIN data_asset_versions v ON v.id = l.asset_version_id
                WHERE l.asset_id = $1 AND l.asset_version_id = $2
                ORDER BY l.created_at DESC
                LIMIT 1
                "#,
            )
            .bind(asset_id)
            .bind(asset_version_id)
            .fetch_optional(&self.pool)
            .await
            .map_err(map_db_error)?
        } else {
            sqlx::query(
                r#"
                SELECT l.*, l.visibility::text AS visibility_text, l.status::text AS status_text,
                       a.review_status AS asset_review_status, a.status AS asset_status,
                       v.status AS asset_version_status, EXISTS(
                    SELECT 1 FROM sales_plans sp
                     WHERE sp.listing_id = l.id AND sp.status = 'active'
                ) AS active_sales_plan_exists
                FROM listings l
                JOIN data_assets a ON a.id = l.asset_id
                JOIN data_asset_versions v ON v.id = l.asset_version_id
                WHERE l.asset_id = $1
                ORDER BY l.created_at DESC
                LIMIT 1
                "#,
            )
            .bind(asset_id)
            .fetch_optional(&self.pool)
            .await
            .map_err(map_db_error)?
        };
        let row = row.ok_or(CatalogError::ListingContextNotFound)?;
        ListingContext::from_row(&row)
    }

    async fn fetch_quality_summary(
        &self,
        asset_id: Uuid,
        asset_version_id: Option<Uuid>,
    ) -> CatalogResult<Value> {
        if let Some(asset_version_id) = asset_version_id {
            let row = sqlx::query(
                r#"
                SELECT profile_json
                FROM data_quality_profiles
                WHERE asset_id = $1 AND version_id = $2
                ORDER BY generated_at DESC
                LIMIT 1
                "#,
            )
            .bind(asset_id)
            .bind(asset_version_id)
            .fetch_optional(&self.pool)
            .await
            .map_err(map_db_error)?;
            if let Some(row) = row {
                return row
                    .try_get::<Value, _>("profile_json")
                    .map_err(map_db_error);
            }
        }
        Ok(json!({}))
    }

    async fn fetch_preview_summary(
        &self,
        asset_id: Uuid,
        asset_version_id: Option<Uuid>,
        sample_available: bool,
        preview_available: bool,
    ) -> CatalogResult<CatalogPreviewSummary> {
        let fields = if preview_available {
            self.fetch_schema_preview_fields(asset_id, asset_version_id, MAX_PREVIEW_FIELDS)
                .await?
        } else {
            Vec::new()
        };
        Ok(CatalogPreviewSummary {
            sample_available,
            preview_available,
            fields,
        })
    }

    async fn fetch_schema_preview_fields(
        &self,
        asset_id: Uuid,
        asset_version_id: Option<Uuid>,
        max_fields: usize,
    ) -> CatalogResult<Vec<CatalogPreviewField>> {
        if max_fields == 0 {
            return Ok(Vec::new());
        }
        let rows = sqlx::query(
            r#"
            SELECT
                t.table_name,
                c.canonical_name,
                c.arrow_type,
                c.description,
                c.ordinal
            FROM data_asset_tables t
            JOIN data_asset_table_columns c ON c.table_id = t.id
            WHERE t.asset_id = $1
              AND t.version_id = COALESCE(
                $2::uuid,
                (SELECT current_version_id FROM data_assets WHERE id = $1)
              )
            ORDER BY t.table_name ASC, c.ordinal ASC
            LIMIT $3
            "#,
        )
        .bind(asset_id)
        .bind(asset_version_id)
        .bind(max_fields as i64)
        .fetch_all(&self.pool)
        .await
        .map_err(map_db_error)?;

        let fields = rows
            .into_iter()
            .filter_map(|row| {
                let name = row
                    .try_get::<String, _>("canonical_name")
                    .ok()
                    .map(|v| v.trim().to_string())
                    .unwrap_or_default();
                if name.is_empty() {
                    return None;
                }
                Some(CatalogPreviewField {
                    table_name: row.try_get("table_name").ok(),
                    name,
                    field_type: row
                        .try_get::<String, _>("arrow_type")
                        .ok()
                        .filter(|v| !v.trim().is_empty())
                        .unwrap_or_else(|| "unknown".to_string()),
                    description: row
                        .try_get::<Option<String>, _>("description")
                        .ok()
                        .flatten()
                        .map(|v| v.trim().to_string())
                        .filter(|v| !v.is_empty()),
                })
            })
            .collect::<Vec<_>>();
        Ok(fields)
    }

    async fn fetch_chain_summary(
        &self,
        asset_id: Uuid,
        asset_version_id: Option<Uuid>,
    ) -> CatalogResult<CatalogChainSummary> {
        let row = if let Some(asset_version_id) = asset_version_id {
            sqlx::query(
                r#"
                SELECT COUNT(1)::bigint AS anchor_count,
                       MAX(anchored_at) AS confirmed_at
                  FROM chain_anchors
                 WHERE subject_type = 'data_asset_version'
                   AND subject_id = $1
                   AND status = 'confirmed'
                "#,
            )
            .bind(asset_version_id)
            .fetch_optional(&self.pool)
            .await
            .map_err(map_db_error)?
        } else {
            sqlx::query(
                r#"
                SELECT COUNT(1)::bigint AS anchor_count,
                       MAX(anchored_at) AS confirmed_at
                  FROM chain_anchors
                 WHERE subject_type = 'data_asset'
                   AND subject_id = $1
                   AND status = 'confirmed'
                "#,
            )
            .bind(asset_id)
            .fetch_optional(&self.pool)
            .await
            .map_err(map_db_error)?
        };
        let anchor_count = row
            .as_ref()
            .and_then(|r| r.try_get::<i64, _>("anchor_count").ok())
            .unwrap_or_default();
        let confirmed_at = row
            .as_ref()
            .and_then(|r| r.try_get::<Option<OffsetDateTime>, _>("confirmed_at").ok())
            .flatten();
        Ok(CatalogChainSummary {
            chain_verified: anchor_count > 0,
            summary: json!({
                "anchor_count": anchor_count,
                "confirmed_at": confirmed_at,
            }),
        })
    }

    async fn fetch_marketplace_metrics(
        &self,
        product_id: Uuid,
    ) -> CatalogResult<Option<CatalogMarketplaceMetrics>> {
        let row = sqlx::query("SELECT * FROM marketplace_metrics WHERE product_id = $1 LIMIT 1")
            .bind(product_id)
            .fetch_optional(&self.pool)
            .await
            .map_err(map_db_error)?;
        row.map(|row| row_to_marketplace_metrics(&row)).transpose()
    }

    async fn recalculate_metrics(
        &self,
        product_id: Uuid,
        listing_id: Uuid,
        asset_id: Uuid,
    ) -> CatalogResult<CatalogMarketplaceMetrics> {
        let row = sqlx::query(
            r#"
            SELECT
              (SELECT COUNT(1)::bigint FROM catalog_impressions WHERE product_id = $1) AS view_count,
              (SELECT MAX(created_at) FROM catalog_impressions WHERE product_id = $1) AS last_viewed_at,
              (SELECT COUNT(1)::bigint FROM catalog_clicks WHERE product_id = $1) AS click_count,
              (SELECT COUNT(1)::bigint FROM catalog_favorites WHERE product_id = $1) AS favorite_count,
              (SELECT COUNT(DISTINCT o.id)::bigint
                 FROM order_items oi
                 JOIN orders o ON o.id = oi.order_id
                WHERE oi.listing_id = $2) AS order_count,
              (SELECT COUNT(DISTINCT o.id)::bigint
                 FROM order_items oi
                 JOIN orders o ON o.id = oi.order_id
                WHERE oi.listing_id = $2 AND o.status = 'paid') AS paid_order_count,
              (SELECT MAX(o.created_at)
                 FROM order_items oi
                 JOIN orders o ON o.id = oi.order_id
                WHERE oi.listing_id = $2) AS last_ordered_at,
              (SELECT COUNT(1)::bigint FROM delivery_download_access_logs WHERE asset_id = $3) AS download_delivery_count,
              (SELECT COUNT(1)::bigint FROM api_call_access_logs WHERE asset_id = $3) AS api_call_count
            "#,
        )
        .bind(product_id)
        .bind(listing_id)
        .bind(asset_id)
        .fetch_optional(&self.pool)
        .await
        .map_err(map_db_error)?;
        let view_count = row
            .as_ref()
            .and_then(|r| r.try_get::<i64, _>("view_count").ok())
            .unwrap_or_default();
        let click_count = row
            .as_ref()
            .and_then(|r| r.try_get::<i64, _>("click_count").ok())
            .unwrap_or_default();
        let favorite_count = row
            .as_ref()
            .and_then(|r| r.try_get::<i64, _>("favorite_count").ok())
            .unwrap_or_default();
        let order_count = row
            .as_ref()
            .and_then(|r| r.try_get::<i64, _>("order_count").ok())
            .unwrap_or_default();
        let paid_order_count = row
            .as_ref()
            .and_then(|r| r.try_get::<i64, _>("paid_order_count").ok())
            .unwrap_or_default();
        let download_delivery_count = row
            .as_ref()
            .and_then(|r| r.try_get::<i64, _>("download_delivery_count").ok())
            .unwrap_or_default();
        let api_call_count = row
            .as_ref()
            .and_then(|r| r.try_get::<i64, _>("api_call_count").ok())
            .unwrap_or_default();
        let last_viewed_at = row
            .as_ref()
            .and_then(|r| {
                r.try_get::<Option<OffsetDateTime>, _>("last_viewed_at")
                    .ok()
            })
            .flatten();
        let last_ordered_at = row
            .as_ref()
            .and_then(|r| {
                r.try_get::<Option<OffsetDateTime>, _>("last_ordered_at")
                    .ok()
            })
            .flatten();
        Ok(CatalogMarketplaceMetrics {
            product_id,
            view_count,
            click_count,
            favorite_count,
            order_count,
            paid_order_count,
            download_delivery_count,
            api_call_count,
            last_viewed_at,
            last_ordered_at,
            popularity_score: view_count as f64
                + click_count as f64 * 2.0
                + order_count as f64 * 5.0,
            conversion_score: if view_count > 0 {
                paid_order_count as f64 / view_count as f64
            } else {
                0.0
            },
            trust_score: paid_order_count as f64
                + download_delivery_count as f64
                + api_call_count as f64,
        })
    }

    async fn track_search_activity(
        &self,
        query: &CatalogSearchQuery,
        response: &CatalogSearchResponse,
        tracking: &CatalogTrackingContext,
    ) -> CatalogResult<()> {
        if self.config.enable_impressions {
            let product_ids: Vec<Uuid> = response.items.iter().map(|item| item.id).collect();
            self.record_product_impressions(&product_ids, "search_result", tracking)
                .await?;
        }
        self.record_search_query(query, response.total, tracking)
            .await?;
        Ok(())
    }

    async fn record_product_impressions(
        &self,
        product_ids: &[Uuid],
        source: &str,
        tracking: &CatalogTrackingContext,
    ) -> CatalogResult<()> {
        if product_ids.is_empty() {
            return Ok(());
        }

        sqlx::query(
            r#"
            INSERT INTO catalog_impressions (
                id, product_id, user_id, anonymous_id, request_id, source, created_at, updated_at
            )
            SELECT
                gen_random_uuid(),
                pid,
                $1,
                $2,
                $3,
                $4,
                NOW(),
                NOW()
            FROM unnest($5::uuid[]) AS pid
            "#,
        )
        .bind(tracking.user_id)
        .bind(tracking.anonymous_id.clone())
        .bind(tracking.request_id.clone())
        .bind(source)
        .bind(product_ids)
        .execute(&self.pool)
        .await
        .map_err(map_db_error)?;

        if self.config.metrics_realtime_update_enabled
            && let Err(err) = self
                .upsert_metrics_last_viewed(product_ids, OffsetDateTime::now_utc())
                .await
        {
            warn!(
                error = %format!("{err:?}"),
                product_count = product_ids.len(),
                "failed to update realtime marketplace last_viewed metrics"
            );
        }

        Ok(())
    }

    async fn record_product_click(
        &self,
        product_id: Uuid,
        click_type: &str,
        tracking: &CatalogTrackingContext,
    ) -> CatalogResult<()> {
        if !self.config.enable_click_tracking {
            return Ok(());
        }
        sqlx::query(
            r#"
            INSERT INTO catalog_clicks (
                id, product_id, user_id, anonymous_id, request_id, click_type, created_at, updated_at
            ) VALUES (
                gen_random_uuid(), $1, $2, $3, $4, $5, NOW(), NOW()
            )
            "#,
        )
        .bind(product_id)
        .bind(tracking.user_id)
        .bind(tracking.anonymous_id.clone())
        .bind(tracking.request_id.clone())
        .bind(click_type)
        .execute(&self.pool)
        .await
        .map_err(map_db_error)?;

        if self.config.metrics_realtime_update_enabled
            && let Err(err) = self.upsert_metrics_click_count(product_id).await
        {
            warn!(
                error = %format!("{err:?}"),
                %product_id,
                click_type,
                "failed to update realtime marketplace click metrics"
            );
        }
        Ok(())
    }

    async fn record_search_query(
        &self,
        query: &CatalogSearchQuery,
        total: i64,
        tracking: &CatalogTrackingContext,
    ) -> CatalogResult<()> {
        let filters = json!({
            "category": query.category,
            "tags": query.tags,
            "seller": query.seller,
            "delivery_mode": query.delivery_mode,
            "price_min": query.price_min,
            "price_max": query.price_max,
            "quality_min": query.quality_min,
            "chain_verified": query.chain_verified,
            "sample_available": query.sample_available,
            "preview_available": query.preview_available,
            "data_region": query.data_region,
            "data_update_frequency": query.data_update_frequency,
            "page": query.page,
            "page_size": query.page_size,
        });
        let result_count = total.clamp(0, i32::MAX as i64) as i32;
        sqlx::query(
            r#"
            INSERT INTO catalog_search_queries (
                id, user_id, anonymous_id, query, filters, sort, result_count, clicked_product_id, request_id, created_at, updated_at
            ) VALUES (
                gen_random_uuid(), $1, $2, $3, $4, $5, $6, NULL, $7, NOW(), NOW()
            )
            "#,
        )
        .bind(tracking.user_id)
        .bind(tracking.anonymous_id.clone())
        .bind(query.q.clone())
        .bind(filters)
        .bind(format!("{:?}", query.sort))
        .bind(result_count)
        .bind(tracking.request_id.clone())
        .execute(&self.pool)
        .await
        .map_err(map_db_error)?;
        Ok(())
    }

    async fn record_public_detail_view(
        &self,
        product_id: Uuid,
        tracking: &CatalogTrackingContext,
    ) -> CatalogResult<()> {
        if !self.config.enable_impressions {
            return Ok(());
        }

        self.record_product_impressions(&[product_id], "product_detail", tracking)
            .await?;
        let _ = self
            .record_product_click(product_id, "detail", tracking)
            .await;

        if let Some(user_id) = tracking.user_id {
            sqlx::query(
                r#"
                INSERT INTO catalog_recently_viewed (
                    id, user_id, product_id, first_viewed_at, last_viewed_at, view_count, created_at, updated_at
                ) VALUES (
                    gen_random_uuid(), $1, $2, NOW(), NOW(), 1, NOW(), NOW()
                )
                ON CONFLICT (user_id, product_id) DO UPDATE
                SET last_viewed_at = NOW(),
                    view_count = catalog_recently_viewed.view_count + 1,
                    updated_at = NOW()
                "#,
            )
            .bind(user_id)
            .bind(product_id)
            .execute(&self.pool)
            .await
            .map_err(map_db_error)?;
        }
        Ok(())
    }

    async fn validate_purchase_intent(
        &self,
        product: &CatalogProductCard,
        plan: &SalesPlanSummary,
        buyer_id: Uuid,
        quantity: i32,
    ) -> CatalogResult<()> {
        validate_purchase_intent_static_checks(product, plan, buyer_id, quantity)?;
        let buyer_row =
            sqlx::query("SELECT status, email_verified_at FROM users WHERE id = $1 LIMIT 1")
                .bind(buyer_id)
                .fetch_optional(&self.pool)
                .await
                .map_err(map_db_error)?;
        let buyer_status = buyer_row
            .as_ref()
            .and_then(|row| row.try_get::<String, _>("status").ok());
        if !matches!(buyer_status.as_deref(), Some("active")) {
            return Err(CatalogError::PurchaseBuyerInactive);
        }
        let buyer_email_verified = buyer_row.as_ref().is_some_and(|row| {
            row.try_get::<Option<OffsetDateTime>, _>("email_verified_at")
                .ok()
                .flatten()
                .is_some_and(is_purchase_email_verified)
        });
        if !buyer_email_verified {
            return Err(CatalogError::PurchaseBuyerEmailNotVerified);
        }
        let listing_status = self
            .fetch_listing(product.asset_id, product.asset_version_id)
            .await?;
        if !listing_status.listing_online() {
            return Err(CatalogError::PurchaseListingOffline);
        }
        if !listing_status.asset_review_approved() {
            return Err(CatalogError::PurchaseAssetNotApproved);
        }
        if !listing_status.asset_status_sellable() {
            return Err(CatalogError::PurchaseAssetNotSellable);
        }
        if !listing_status.asset_version_active() {
            return Err(CatalogError::PurchaseAssetVersionInactive);
        }
        let seller_active = self
            .fetch_seller_profile_by_id(product.seller_id)
            .await?
            .map(|p| p.status == "active")
            .unwrap_or(false);
        if !seller_active {
            return Err(CatalogError::PurchaseSellerSuspended);
        }
        Ok(())
    }

    async fn upsert_metrics_last_viewed(
        &self,
        product_ids: &[Uuid],
        viewed_at: OffsetDateTime,
    ) -> CatalogResult<()> {
        if product_ids.is_empty() {
            return Ok(());
        }
        sqlx::query(
            r#"
            INSERT INTO marketplace_metrics (
                id, product_id, view_count, click_count, favorite_count, order_count,
                paid_order_count, download_delivery_count, api_call_count, last_viewed_at,
                last_ordered_at, popularity_score, conversion_score, trust_score,
                created_at, updated_at
            )
            SELECT
                gen_random_uuid(),
                grouped.product_id,
                grouped.view_inc,
                0,
                0,
                0,
                0,
                0,
                0,
                $2,
                NULL,
                0,
                0,
                0,
                NOW(),
                NOW()
            FROM (
                SELECT pid AS product_id, COUNT(1)::bigint AS view_inc
                FROM unnest($1::uuid[]) AS pid
                GROUP BY pid
            ) AS grouped
            ON CONFLICT (product_id) DO UPDATE
            SET view_count = marketplace_metrics.view_count + EXCLUDED.view_count,
                last_viewed_at = CASE
                    WHEN marketplace_metrics.last_viewed_at IS NULL THEN EXCLUDED.last_viewed_at
                    ELSE GREATEST(marketplace_metrics.last_viewed_at, EXCLUDED.last_viewed_at)
                END,
                updated_at = NOW()
            "#,
        )
        .bind(product_ids)
        .bind(viewed_at)
        .execute(&self.pool)
        .await
        .map_err(map_db_error)?;
        Ok(())
    }

    async fn upsert_metrics_click_count(&self, product_id: Uuid) -> CatalogResult<()> {
        sqlx::query(
            r#"
            INSERT INTO marketplace_metrics (
                id, product_id, view_count, click_count, favorite_count, order_count,
                paid_order_count, download_delivery_count, api_call_count, last_viewed_at,
                last_ordered_at, popularity_score, conversion_score, trust_score,
                created_at, updated_at
            ) VALUES (
                gen_random_uuid(), $1, 0, 1, 0, 0,
                0, 0, 0, NULL, NULL, 0, 0, 0, NOW(), NOW()
            )
            ON CONFLICT (product_id) DO UPDATE
            SET click_count = marketplace_metrics.click_count + 1,
                updated_at = NOW()
            "#,
        )
        .bind(product_id)
        .execute(&self.pool)
        .await
        .map_err(map_db_error)?;
        Ok(())
    }

    async fn upsert_metrics_last_ordered_for_listing(
        &self,
        listing_id: Uuid,
        ordered_at: OffsetDateTime,
    ) -> CatalogResult<()> {
        sqlx::query(
            r#"
            INSERT INTO marketplace_metrics (
                id, product_id, view_count, click_count, favorite_count, order_count,
                paid_order_count, download_delivery_count, api_call_count, last_viewed_at,
                last_ordered_at, popularity_score, conversion_score, trust_score,
                created_at, updated_at
            )
            SELECT
                gen_random_uuid(),
                cp.id,
                0,
                0,
                0,
                0,
                0,
                0,
                0,
                NULL,
                $2,
                0,
                0,
                0,
                NOW(),
                NOW()
            FROM catalog_products cp
            WHERE cp.listing_id = $1
            ON CONFLICT (product_id) DO UPDATE
            SET last_ordered_at = CASE
                    WHEN marketplace_metrics.last_ordered_at IS NULL THEN EXCLUDED.last_ordered_at
                    ELSE GREATEST(marketplace_metrics.last_ordered_at, EXCLUDED.last_ordered_at)
                END,
                updated_at = NOW()
            "#,
        )
        .bind(listing_id)
        .bind(ordered_at)
        .execute(&self.pool)
        .await
        .map_err(map_db_error)?;
        Ok(())
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CatalogTrackingContext {
    pub user_id: Option<Uuid>,
    pub anonymous_id: Option<String>,
    pub request_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CatalogSearchQuery {
    pub q: Option<String>,
    pub category: Option<String>,
    pub tags: Vec<String>,
    pub seller: Option<String>,
    pub delivery_mode: Option<String>,
    pub price_min: Option<i64>,
    pub price_max: Option<i64>,
    pub quality_min: Option<f64>,
    pub chain_verified: Option<bool>,
    pub sample_available: Option<bool>,
    pub preview_available: Option<bool>,
    pub data_region: Option<String>,
    pub data_update_frequency: Option<String>,
    pub sort: CatalogSearchSort,
    pub page: i64,
    pub page_size: i64,
}

impl CatalogSearchQuery {
    pub fn normalize(mut self, default_page_size: u64, max_page_size: u64) -> Self {
        self.page = self.page.max(1);
        self.page_size = if self.page_size <= 0 {
            default_page_size as i64
        } else {
            self.page_size.min(max_page_size as i64)
        };
        self
    }
}

impl Default for CatalogSearchQuery {
    fn default() -> Self {
        Self {
            q: None,
            category: None,
            tags: Vec::new(),
            seller: None,
            delivery_mode: None,
            price_min: None,
            price_max: None,
            quality_min: None,
            chain_verified: None,
            sample_available: None,
            preview_available: None,
            data_region: None,
            data_update_frequency: None,
            sort: CatalogSearchSort::Relevance,
            page: 1,
            page_size: 20,
        }
    }
}

#[async_trait]
pub trait CatalogSearchEngine: Send + Sync {
    async fn search(
        &self,
        pool: &PgPool,
        query: &CatalogSearchQuery,
    ) -> CatalogResult<CatalogSearchResponse>;
}

#[derive(Clone)]
pub struct PostgresCatalogSearchEngine {
    pub language: String,
    pub trigram_threshold: f64,
    pub relevance_weights: CatalogSearchRelevanceWeightsConfig,
    pub freshness: CatalogSearchFreshnessConfig,
}

#[async_trait]
impl CatalogSearchEngine for PostgresCatalogSearchEngine {
    async fn search(
        &self,
        pool: &PgPool,
        query: &CatalogSearchQuery,
    ) -> CatalogResult<CatalogSearchResponse> {
        let query_text = query.q.as_deref().map(str::trim).filter(|q| !q.is_empty());
        let (weight_text, weight_trust, weight_freshness, weight_popularity) =
            normalize_relevance_weights(&self.relevance_weights);
        let default_half_life_hours =
            i32::try_from(self.freshness.default_half_life_hours).unwrap_or(168);
        let max_half_life_hours = i32::try_from(self.freshness.max_half_life_hours).unwrap_or(8760);
        let min_half_life_hours = i32::try_from(self.freshness.min_half_life_hours).unwrap_or(1);

        let mut builder = QueryBuilder::new(
            "SELECT cp.*, sp.public_slug AS seller_public_slug, sp.display_name AS seller_display_name",
        );
        builder.push(", COALESCE(sd.popularity_score, 0)::double precision AS popularity_score");
        builder.push(", COALESCE(sd.sales_score, 0)::double precision AS sales_score");
        builder.push(", COALESCE(sd.trust_score, 0)::double precision AS trust_score");
        builder.push(
            ", LEAST(1.0, GREATEST(0.0, EXP(-LN(2.0) * (
                EXTRACT(EPOCH FROM (NOW() - COALESCE(sd.freshness_ref_at, cp.published_at, sd.indexed_at, sd.created_at, NOW())))
                / (GREATEST(LEAST(COALESCE(sd.freshness_half_life_hours, ",
        );
        builder.push_bind(default_half_life_hours);
        builder.push("), ");
        builder.push_bind(max_half_life_hours);
        builder.push("), ");
        builder.push_bind(min_half_life_hours);
        builder.push(")::double precision * 3600.0))))) AS _rank_freshness");
        if let Some(q) = query_text {
            builder.push(", CASE WHEN sd.search_vector @@ plainto_tsquery(");
            builder.push_bind(self.language.clone());
            builder.push("::regconfig, ");
            builder.push_bind(q.to_string());
            builder.push(") THEN ts_rank_cd(sd.search_vector, plainto_tsquery(");
            builder.push_bind(self.language.clone());
            builder.push("::regconfig, ");
            builder.push_bind(q.to_string());
            builder.push("), 32) ELSE 0 END AS _rank_text");
            builder.push(", COALESCE(similarity(sd.search_text, ");
            builder.push_bind(q.to_string());
            builder.push("), 0) AS _rank_fuzzy");
        } else {
            builder.push(", 0.0::double precision AS _rank_text");
            builder.push(", 0.0::double precision AS _rank_fuzzy");
        }

        append_catalog_search_scope(
            &mut builder,
            query,
            &self.language,
            self.trigram_threshold,
            None,
        );

        match query.sort {
            CatalogSearchSort::Relevance => {
                builder.push(" ORDER BY (");
                builder.push_bind(weight_text);
                builder.push(" * (");
                if let Some(q) = query_text {
                    builder.push("CASE WHEN sd.search_vector @@ plainto_tsquery(");
                    builder.push_bind(self.language.clone());
                    builder.push("::regconfig, ");
                    builder.push_bind(q.to_string());
                    builder.push(") THEN ts_rank_cd(sd.search_vector, plainto_tsquery(");
                    builder.push_bind(self.language.clone());
                    builder.push("::regconfig, ");
                    builder.push_bind(q.to_string());
                    builder.push("), 32) ELSE 0 END");
                    builder.push(" + 0.35 * COALESCE(similarity(sd.search_text, ");
                    builder.push_bind(q.to_string());
                    builder.push("), 0)");
                } else {
                    builder.push("0.0::double precision");
                }
                builder.push(") + ");
                builder.push_bind(weight_trust);
                builder.push(" * COALESCE(sd.trust_score, 0) + ");
                builder.push_bind(weight_freshness);
                builder.push(
                    " * LEAST(1.0, GREATEST(0.0, EXP(-LN(2.0) * (
                        EXTRACT(EPOCH FROM (NOW() - COALESCE(sd.freshness_ref_at, cp.published_at, sd.indexed_at, sd.created_at, NOW())))
                        / (GREATEST(LEAST(COALESCE(sd.freshness_half_life_hours, ",
                );
                builder.push_bind(default_half_life_hours);
                builder.push("), ");
                builder.push_bind(max_half_life_hours);
                builder.push("), ");
                builder.push_bind(min_half_life_hours);
                builder.push(")::double precision * 3600.0))))) + ");
                builder.push_bind(weight_popularity);
                builder.push(
                    " * COALESCE(sd.popularity_score, 0)) DESC, cp.published_at DESC NULLS LAST",
                );
            }
            CatalogSearchSort::PublishedDesc => {
                builder.push(" ORDER BY cp.published_at DESC NULLS LAST");
            }
            CatalogSearchSort::PriceAsc => {
                builder.push(" ORDER BY COALESCE(cp.min_price_cents, 0) ASC");
            }
            CatalogSearchSort::PriceDesc => {
                builder.push(" ORDER BY COALESCE(cp.max_price_cents, 0) DESC");
            }
            CatalogSearchSort::QualityDesc => {
                builder.push(" ORDER BY COALESCE(cp.quality_score, 0) DESC");
            }
            CatalogSearchSort::TrustDesc => {
                builder.push(" ORDER BY COALESCE(sd.trust_score, 0) DESC");
            }
            CatalogSearchSort::PopularityDesc => {
                builder.push(" ORDER BY COALESCE(sd.popularity_score, 0) DESC");
            }
            CatalogSearchSort::SalesDesc => {
                builder.push(" ORDER BY COALESCE(sd.sales_score, 0) DESC");
            }
        }
        builder.push(" LIMIT ");
        builder.push_bind(query.page_size);
        builder.push(" OFFSET ");
        builder.push_bind((query.page - 1) * query.page_size);

        let rows = builder.build().fetch_all(pool).await.map_err(|err| {
            error!(error = %err, "catalog search rows query failed");
            map_db_error(err)
        })?;
        let items = rows
            .iter()
            .map(row_to_product_card)
            .collect::<CatalogResult<Vec<_>>>()?;
        let mut count_builder = QueryBuilder::new("SELECT COUNT(1)");
        append_catalog_search_scope(
            &mut count_builder,
            query,
            &self.language,
            self.trigram_threshold,
            None,
        );
        let total = count_builder
            .build_query_scalar::<i64>()
            .fetch_one(pool)
            .await
            .map_err(|err| {
                error!(error = %err, "catalog search count query failed");
                map_db_error(err)
            })?;
        let facets = load_facets(pool, query, &self.language, self.trigram_threshold).await?;
        Ok(CatalogSearchResponse {
            items,
            facets,
            total,
            page: query.page,
            page_size: query.page_size,
            sort: query.sort,
            query: query.q.clone(),
        })
    }
}

#[derive(Clone)]
pub struct MeilisearchCatalogSearchEngine {
    pub endpoint: String,
    pub fallback: PostgresCatalogSearchEngine,
}

#[async_trait]
impl CatalogSearchEngine for MeilisearchCatalogSearchEngine {
    async fn search(
        &self,
        pool: &PgPool,
        query: &CatalogSearchQuery,
    ) -> CatalogResult<CatalogSearchResponse> {
        if self.endpoint.trim().is_empty() {
            warn!("meilisearch endpoint is empty; falling back to postgres catalog search");
        } else {
            warn!(
                endpoint = %self.endpoint,
                "meilisearch provider requested but adapter runs in postgres fallback mode"
            );
        }
        self.fallback.search(pool, query).await
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct CatalogChainSummary {
    chain_verified: bool,
    summary: Value,
}

#[derive(Debug, Clone)]
struct CatalogProductProjectionResult {
    publicly_visible: bool,
}

#[derive(Debug, Clone)]
struct ListingContext {
    id: Uuid,
    title: String,
    summary: String,
    description: Option<String>,
    category_id: Option<Uuid>,
    tags: Vec<String>,
    visibility: String,
    status: String,
    review_status: String,
    asset_review_status: Option<String>,
    asset_status: Option<String>,
    asset_version_status: Option<String>,
    data_domain: Option<String>,
    data_region: Option<String>,
    data_update_frequency: Option<String>,
    data_time_coverage: Value,
    quality_score: Option<f64>,
    quality_grade: Option<String>,
    delivery_modes: Vec<String>,
    min_price_cents: Option<i64>,
    max_price_cents: Option<i64>,
    currency: String,
    sample_available: bool,
    preview_available: bool,
    updated_at: OffsetDateTime,
}

impl ListingContext {
    fn from_row(row: &PgRow) -> CatalogResult<Self> {
        Ok(Self {
            id: row.try_get("id").map_err(map_db_error)?,
            title: row.try_get("title").map_err(map_db_error)?,
            summary: row.try_get("summary").map_err(map_db_error)?,
            description: row.try_get("description").ok(),
            category_id: row.try_get("category_id").ok(),
            tags: row.try_get("tags").unwrap_or_default(),
            visibility: row
                .try_get("visibility_text")
                .or_else(|_| row.try_get("visibility"))
                .map_err(map_db_error)?,
            status: row
                .try_get("status_text")
                .or_else(|_| row.try_get("status"))
                .map_err(map_db_error)?,
            review_status: row
                .try_get("review_status")
                .unwrap_or_else(|_| "pending".to_string()),
            asset_review_status: row.try_get("asset_review_status").ok(),
            asset_status: row.try_get("asset_status").ok(),
            asset_version_status: row.try_get("asset_version_status").ok(),
            data_domain: row.try_get("data_domain").ok(),
            data_region: row.try_get("data_region").ok(),
            data_update_frequency: row.try_get("data_update_frequency").ok(),
            data_time_coverage: row
                .try_get("data_time_coverage")
                .unwrap_or_else(|_| json!({})),
            quality_score: row.try_get("quality_score").ok(),
            quality_grade: row.try_get("quality_grade").ok(),
            delivery_modes: row.try_get("delivery_modes").unwrap_or_default(),
            min_price_cents: row.try_get("min_price_cents").ok(),
            max_price_cents: row.try_get("max_price_cents").ok(),
            currency: row
                .try_get("currency")
                .unwrap_or_else(|_| "CNY".to_string()),
            sample_available: row.try_get("sample_available").unwrap_or(false),
            preview_available: row.try_get("preview_available").unwrap_or(false),
            updated_at: row
                .try_get("updated_at")
                .unwrap_or_else(|_| OffsetDateTime::now_utc()),
        })
    }

    fn listing_online(&self) -> bool {
        self.status == "active" && self.visibility == "public"
    }

    fn asset_version_active(&self) -> bool {
        matches!(self.asset_version_status.as_deref(), Some("approved"))
    }

    fn asset_review_approved(&self) -> bool {
        matches!(
            self.asset_review_status.as_deref(),
            Some("approved") | Some("auto_approved")
        )
    }

    fn asset_status_sellable(&self) -> bool {
        matches!(self.asset_status.as_deref(), Some("approved"))
    }
}

fn snapshot_reason_for_job(job: &CatalogIndexJobSummary, listing: &ListingContext) -> String {
    match job.source_type.as_str() {
        "quality_profile" => "quality_updated".to_string(),
        "sales_plan" => "sales_plan_updated".to_string(),
        "chain_anchor" => "chain_proof_updated".to_string(),
        "asset" | "asset_version" => "asset_updated".to_string(),
        "listing" if listing.status == "active" => "initial_publish".to_string(),
        _ => "manual_refresh".to_string(),
    }
}

fn job_type_as_str(job_type: CatalogIndexJobType) -> &'static str {
    match job_type {
        CatalogIndexJobType::UpsertProduct => "upsert_product",
        CatalogIndexJobType::RefreshSearchDocument => "refresh_search_document",
        CatalogIndexJobType::RefreshSnapshot => "refresh_snapshot",
        CatalogIndexJobType::UnpublishProduct => "unpublish_product",
        CatalogIndexJobType::DeleteProduct => "delete_product",
    }
}

fn derive_catalog_product_status(public: bool, listing_status: &str) -> CatalogProductStatus {
    if public {
        CatalogProductStatus::Published
    } else if listing_status == "archived" {
        CatalogProductStatus::Archived
    } else if listing_status == "force_unlisted" {
        CatalogProductStatus::Suspended
    } else {
        CatalogProductStatus::Hidden
    }
}

fn catalog_product_status_as_str(status: CatalogProductStatus) -> &'static str {
    match status {
        CatalogProductStatus::Draft => "draft",
        CatalogProductStatus::Indexing => "indexing",
        CatalogProductStatus::Published => "published",
        CatalogProductStatus::Hidden => "hidden",
        CatalogProductStatus::Suspended => "suspended",
        CatalogProductStatus::Archived => "archived",
    }
}

fn build_catalog_index_job_idempotency_key(
    product_id: Option<Uuid>,
    source_type: &str,
    source_id: Uuid,
    job_type_str: &str,
    reason: &str,
) -> String {
    let source_key = format!("{source_type}:{source_id}:{job_type_str}");
    format!(
        "{:x}",
        Sha256::digest(format!("{source_key}:{reason}:{:?}", product_id).as_bytes())
    )
}

fn normalize_relevance_weights(
    weights: &CatalogSearchRelevanceWeightsConfig,
) -> (f64, f64, f64, f64) {
    let text = weights.text.max(0.0);
    let trust = weights.trust.max(0.0);
    let freshness = weights.freshness.max(0.0);
    let popularity = weights.popularity.max(0.0);
    let sum = text + trust + freshness + popularity;
    if sum <= f64::EPSILON {
        (0.55, 0.20, 0.15, 0.10)
    } else {
        (text / sum, trust / sum, freshness / sum, popularity / sum)
    }
}

fn normalize_update_frequency_token(raw: &str) -> String {
    raw.trim().to_ascii_lowercase().replace(['-', ' '], "_")
}

fn resolve_freshness_half_life_hours(
    config: &CatalogSearchFreshnessConfig,
    update_frequency: Option<&str>,
) -> u64 {
    let configured = update_frequency
        .map(normalize_update_frequency_token)
        .and_then(|key| {
            config
                .half_life_by_update_frequency
                .iter()
                .find(|(candidate, _)| normalize_update_frequency_token(candidate) == key)
                .map(|(_, value)| *value)
        })
        .unwrap_or(config.default_half_life_hours);
    configured.clamp(config.min_half_life_hours, config.max_half_life_hours)
}

fn compute_freshness_score(
    freshness_ref_at: OffsetDateTime,
    half_life_hours: u64,
    now: OffsetDateTime,
) -> f64 {
    let age_seconds = (now - freshness_ref_at).whole_seconds().max(0) as f64;
    let half_life_seconds = (half_life_hours.max(1) as f64) * 3600.0;
    (-std::f64::consts::LN_2 * (age_seconds / half_life_seconds))
        .exp()
        .clamp(0.0, 1.0)
}

fn collect_search_data_fields(fields: &[CatalogPreviewField], limit: usize) -> Vec<String> {
    if limit == 0 {
        return Vec::new();
    }
    let mut out = Vec::with_capacity(fields.len().min(limit));
    for field in fields {
        let normalized = normalize_catalog_slug(&field.name);
        if normalized.is_empty() || out.contains(&normalized) {
            continue;
        }
        out.push(normalized);
        if out.len() >= limit {
            break;
        }
    }
    out
}

fn map_db_error(_err: impl std::fmt::Display) -> CatalogError {
    if std::env::var("HERMES_CATALOG_DEBUG_ERRORS").ok().as_deref() == Some("1") {
        CatalogError::Unprocessable(_err.to_string())
    } else {
        CatalogError::Internal
    }
}

async fn append_catalog_event(
    pool: &PgPool,
    env: &str,
    tx: &mut Transaction<'_, sqlx::Postgres>,
    event_type: &str,
    aggregate_type: &str,
    aggregate_id: Uuid,
    actor_user_id: Option<Uuid>,
    payload: Value,
) -> CatalogResult<()> {
    let subject = format!("hermes.{env}.{event_type}");
    PgOutboxRepository::new(pool.clone())
        .append_in_tx(
            tx,
            NewOutboxEvent {
                event_type: event_type.to_string(),
                event_version: 1,
                subject,
                aggregate_type: Some(aggregate_type.to_string()),
                aggregate_id: Some(aggregate_id),
                actor_user_id,
                correlation_id: None,
                causation_id: None,
                payload,
                metadata: json!({}),
            },
        )
        .await
        .map_err(|_| CatalogError::OutboxOperationFailed)?;
    Ok(())
}

async fn append_catalog_outbox_event(
    pool: &PgPool,
    env: &str,
    event_type: &str,
    aggregate_type: &str,
    aggregate_id: Uuid,
    payload: Value,
) -> CatalogResult<()> {
    let mut tx = pool
        .begin()
        .await
        .map_err(|_| CatalogError::OutboxOperationFailed)?;
    append_catalog_event(
        pool,
        env,
        &mut tx,
        event_type,
        aggregate_type,
        aggregate_id,
        None,
        payload,
    )
    .await?;
    tx.commit()
        .await
        .map_err(|_| CatalogError::OutboxOperationFailed)?;
    Ok(())
}

fn row_to_category_summary(row: &PgRow) -> CatalogResult<CatalogCategorySummary> {
    Ok(CatalogCategorySummary {
        id: row.try_get("id").map_err(map_db_error)?,
        code: row.try_get("code").map_err(map_db_error)?,
        name: row.try_get("name").map_err(map_db_error)?,
        description: row.try_get("description").ok(),
        parent_id: row.try_get("parent_id").ok(),
        sort_order: row.try_get("sort_order").unwrap_or_default(),
        is_active: row.try_get("is_active").unwrap_or(true),
        children: Vec::new(),
    })
}

fn build_category_tree(mut flat: Vec<CatalogCategorySummary>) -> Vec<CatalogCategorySummary> {
    let mut by_parent: HashMap<Option<Uuid>, Vec<CatalogCategorySummary>> = HashMap::new();
    for category in flat.drain(..) {
        by_parent
            .entry(category.parent_id)
            .or_default()
            .push(category);
    }
    fn attach(
        parent: Option<Uuid>,
        by_parent: &mut HashMap<Option<Uuid>, Vec<CatalogCategorySummary>>,
    ) -> Vec<CatalogCategorySummary> {
        let mut nodes = by_parent.remove(&parent).unwrap_or_default();
        for node in &mut nodes {
            node.children = attach(Some(node.id), by_parent);
        }
        nodes.sort_by(|a, b| a.sort_order.cmp(&b.sort_order).then(a.name.cmp(&b.name)));
        nodes
    }
    attach(None, &mut by_parent)
}

fn row_to_tag_summary(row: &PgRow) -> CatalogResult<CatalogTagSummary> {
    Ok(CatalogTagSummary {
        id: row.try_get("id").map_err(map_db_error)?,
        slug: row.try_get("slug").map_err(map_db_error)?,
        name: row.try_get("name").map_err(map_db_error)?,
        tag_type: match row
            .try_get::<String, _>("tag_type")
            .map_err(map_db_error)?
            .as_str()
        {
            "domain" => domain_marketplace::CatalogTagType::Domain,
            "scenario" => domain_marketplace::CatalogTagType::Scenario,
            "format" => domain_marketplace::CatalogTagType::Format,
            "quality" => domain_marketplace::CatalogTagType::Quality,
            "delivery" => domain_marketplace::CatalogTagType::Delivery,
            "chain" => domain_marketplace::CatalogTagType::Chain,
            _ => domain_marketplace::CatalogTagType::Custom,
        },
        usage_count: row.try_get("usage_count").unwrap_or_default(),
        status: match row
            .try_get::<String, _>("status")
            .map_err(map_db_error)?
            .as_str()
        {
            "hidden" => CatalogTagStatus::Hidden,
            "archived" => CatalogTagStatus::Archived,
            _ => CatalogTagStatus::Active,
        },
    })
}

fn row_to_seller_public_profile(row: &PgRow) -> CatalogResult<CatalogSellerPublicProfile> {
    Ok(CatalogSellerPublicProfile {
        id: row.try_get("id").map_err(map_db_error)?,
        seller_id: row.try_get("seller_id").map_err(map_db_error)?,
        public_slug: row.try_get("public_slug").map_err(map_db_error)?,
        display_name: row.try_get("display_name").map_err(map_db_error)?,
        avatar_url: row.try_get("avatar_url").ok(),
        bio: row.try_get("bio").ok(),
        data_domains: row.try_get("data_domains").unwrap_or_default(),
        published_product_count: row.try_get("published_product_count").unwrap_or_default(),
        total_sales_count: row.try_get("total_sales_count").unwrap_or_default(),
        average_quality_score: row.try_get("average_quality_score").ok(),
        chain_verified_product_count: row
            .try_get("chain_verified_product_count")
            .unwrap_or_default(),
        trust_summary: row.try_get("trust_summary").unwrap_or_else(|_| json!({})),
        status: row
            .try_get("status")
            .unwrap_or_else(|_| "active".to_string()),
        created_at: row
            .try_get("created_at")
            .unwrap_or_else(|_| OffsetDateTime::now_utc()),
        updated_at: row
            .try_get("updated_at")
            .unwrap_or_else(|_| OffsetDateTime::now_utc()),
    })
}

fn row_to_product_card(row: &PgRow) -> CatalogResult<CatalogProductCard> {
    Ok(CatalogProductCard {
        id: row.try_get("id").map_err(map_db_error)?,
        listing_id: row.try_get("listing_id").map_err(map_db_error)?,
        public_slug: row.try_get("public_slug").map_err(map_db_error)?,
        title: row.try_get("title").map_err(map_db_error)?,
        subtitle: row.try_get("subtitle").ok(),
        summary: row.try_get("summary").map_err(map_db_error)?,
        description: row.try_get("description").ok(),
        seller_id: row.try_get("seller_id").map_err(map_db_error)?,
        seller_public_slug: row.try_get("seller_public_slug").ok(),
        seller_display_name: row.try_get("seller_display_name").ok(),
        asset_id: row.try_get("asset_id").map_err(map_db_error)?,
        asset_version_id: row.try_get("asset_version_id").ok(),
        category_ids: row.try_get("category_ids").unwrap_or_default(),
        tag_slugs: row.try_get("tag_slugs").unwrap_or_default(),
        delivery_modes: row.try_get("delivery_modes").unwrap_or_default(),
        data_domain: row.try_get("data_domain").ok(),
        data_region: row.try_get("data_region").ok(),
        data_update_frequency: row.try_get("data_update_frequency").ok(),
        quality_score: row.try_get("quality_score").ok(),
        quality_grade: row.try_get("quality_grade").ok(),
        chain_verified: row.try_get("chain_verified").unwrap_or(false),
        sample_available: row.try_get("sample_available").unwrap_or(false),
        preview_available: row.try_get("preview_available").unwrap_or(false),
        min_price_cents: row.try_get("min_price_cents").ok(),
        max_price_cents: row.try_get("max_price_cents").ok(),
        currency: row
            .try_get("currency")
            .unwrap_or_else(|_| "CNY".to_string()),
        sales_plan_count: row.try_get("sales_plan_count").unwrap_or_default(),
        popularity_score: row.try_get("popularity_score").unwrap_or_default(),
        sales_score: row.try_get("sales_score").unwrap_or_default(),
        trust_score: row.try_get("trust_score").unwrap_or_default(),
        published_at: row.try_get("published_at").ok(),
    })
}

fn row_to_marketplace_metrics(row: &PgRow) -> CatalogResult<CatalogMarketplaceMetrics> {
    Ok(CatalogMarketplaceMetrics {
        product_id: row.try_get("product_id").map_err(map_db_error)?,
        view_count: row.try_get("view_count").unwrap_or_default(),
        click_count: row.try_get("click_count").unwrap_or_default(),
        favorite_count: row.try_get("favorite_count").unwrap_or_default(),
        order_count: row.try_get("order_count").unwrap_or_default(),
        paid_order_count: row.try_get("paid_order_count").unwrap_or_default(),
        download_delivery_count: row.try_get("download_delivery_count").unwrap_or_default(),
        api_call_count: row.try_get("api_call_count").unwrap_or_default(),
        last_viewed_at: row.try_get("last_viewed_at").ok(),
        last_ordered_at: row.try_get("last_ordered_at").ok(),
        popularity_score: row.try_get("popularity_score").unwrap_or_default(),
        conversion_score: row.try_get("conversion_score").unwrap_or_default(),
        trust_score: row.try_get("trust_score").unwrap_or_default(),
    })
}

fn row_to_index_job(row: &PgRow) -> CatalogResult<CatalogIndexJobSummary> {
    Ok(CatalogIndexJobSummary {
        id: row.try_get("id").map_err(map_db_error)?,
        product_id: row.try_get("product_id").ok(),
        source_type: row.try_get("source_type").map_err(map_db_error)?,
        source_id: row.try_get("source_id").map_err(map_db_error)?,
        job_type: row.try_get("job_type").map_err(map_db_error)?,
        status: row.try_get("status").map_err(map_db_error)?,
        priority: row.try_get("priority").unwrap_or_default(),
        idempotency_key: row.try_get("idempotency_key").map_err(map_db_error)?,
        scheduled_at: row
            .try_get("scheduled_at")
            .unwrap_or_else(|_| OffsetDateTime::now_utc()),
        locked_by: row.try_get("locked_by").ok(),
        locked_until: row.try_get("locked_until").ok(),
        attempts: row.try_get("attempts").unwrap_or_default(),
        max_attempts: row.try_get("max_attempts").unwrap_or_default(),
        last_error: row.try_get("last_error").ok(),
        created_at: row
            .try_get("created_at")
            .unwrap_or_else(|_| OffsetDateTime::now_utc()),
        updated_at: row
            .try_get("updated_at")
            .unwrap_or_else(|_| OffsetDateTime::now_utc()),
    })
}

fn row_to_curation_summary(row: &PgRow) -> CatalogResult<CatalogCurationSummary> {
    Ok(CatalogCurationSummary {
        id: row.try_get("id").map_err(map_db_error)?,
        curation_key: row.try_get("curation_key").map_err(map_db_error)?,
        title: row.try_get("title").map_err(map_db_error)?,
        description: row.try_get("description").ok(),
        product_id: row.try_get("product_id").map_err(map_db_error)?,
        sort_order: row.try_get("sort_order").unwrap_or_default(),
        status: match row
            .try_get::<String, _>("status")
            .map_err(map_db_error)?
            .as_str()
        {
            "hidden" => CatalogCurationStatus::Hidden,
            "expired" => CatalogCurationStatus::Expired,
            _ => CatalogCurationStatus::Active,
        },
        starts_at: row.try_get("starts_at").ok(),
        ends_at: row.try_get("ends_at").ok(),
        created_by: row.try_get("created_by").map_err(map_db_error)?,
        created_at: row
            .try_get("created_at")
            .unwrap_or_else(|_| OffsetDateTime::now_utc()),
        updated_at: row
            .try_get("updated_at")
            .unwrap_or_else(|_| OffsetDateTime::now_utc()),
    })
}

fn row_to_sales_plan_summary(row: &PgRow) -> CatalogResult<SalesPlanSummary> {
    let billing_model_value = row
        .try_get::<String, _>("billing_model_text")
        .or_else(|_| row.try_get::<String, _>("billing_model"))
        .map_err(map_db_error)?;
    let billing_model = match billing_model_value.as_str() {
        "subscription" => domain_marketplace::BillingModel::Subscription,
        "usage_based" => domain_marketplace::BillingModel::UsageBased,
        _ => domain_marketplace::BillingModel::OneTime,
    };
    let license_scope_value = row
        .try_get::<String, _>("license_scope_text")
        .or_else(|_| row.try_get::<String, _>("license_scope"))
        .map_err(map_db_error)?;
    let license_scope = match license_scope_value.as_str() {
        "time_limited" => domain_marketplace::LicenseScope::TimeLimited,
        "api_subscription" => domain_marketplace::LicenseScope::ApiSubscription,
        "usage_based" => domain_marketplace::LicenseScope::UsageBased,
        "hybrid" => domain_marketplace::LicenseScope::Hybrid,
        _ => domain_marketplace::LicenseScope::DownloadOnce,
    };
    let delivery_mode_value = row
        .try_get::<String, _>("delivery_mode_text")
        .or_else(|_| row.try_get::<String, _>("delivery_mode"))
        .map_err(map_db_error)?;
    let delivery_mode = match delivery_mode_value.as_str() {
        "api" => domain_marketplace::DeliveryMode::Api,
        "download_and_api" => domain_marketplace::DeliveryMode::DownloadAndApi,
        _ => domain_marketplace::DeliveryMode::Download,
    };
    let status_value = row
        .try_get::<String, _>("status_text")
        .or_else(|_| row.try_get::<String, _>("status"))
        .map_err(map_db_error)?;
    let status = match status_value.as_str() {
        "draft" => SalesPlanStatus::Draft,
        "paused" => SalesPlanStatus::Paused,
        "archived" => SalesPlanStatus::Archived,
        _ => SalesPlanStatus::Active,
    };

    let price = row
        .try_get::<Decimal, _>("price_amount")
        .map_err(map_db_error)?
        .round_dp(6)
        .to_string();
    Ok(SalesPlanSummary {
        id: row.try_get("id").map_err(map_db_error)?,
        listing_id: row.try_get("listing_id").map_err(map_db_error)?,
        seller_id: row.try_get("seller_id").map_err(map_db_error)?,
        asset_id: row.try_get("asset_id").map_err(map_db_error)?,
        asset_version_id: row.try_get("asset_version_id").map_err(map_db_error)?,
        name: row.try_get("name").map_err(map_db_error)?,
        description: row.try_get("description").ok(),
        status,
        billing_model,
        license_scope,
        delivery_mode,
        currency: row
            .try_get::<String, _>("currency")
            .map_err(map_db_error)?
            .to_ascii_uppercase(),
        price_amount: price,
        valid_days: row.try_get("valid_days").ok(),
        download_limit: row.try_get("download_limit").ok(),
        api_call_limit: row.try_get("api_call_limit").ok(),
        api_rate_limit_per_minute: row.try_get("api_rate_limit_per_minute").ok(),
        min_purchase_quantity: row.try_get("min_purchase_quantity").unwrap_or(1),
        max_purchase_quantity: row.try_get("max_purchase_quantity").ok(),
        terms: row.try_get("terms").unwrap_or_else(|_| json!({})),
        active_version_no: row.try_get("active_version_no").unwrap_or(1),
        active_version_id: row.try_get("active_version_id").ok(),
        activated_at: row.try_get("activated_at").ok(),
        paused_at: row.try_get("paused_at").ok(),
        archived_at: row.try_get("archived_at").ok(),
        created_at: row.try_get("created_at").map_err(map_db_error)?,
        updated_at: row.try_get("updated_at").map_err(map_db_error)?,
    })
}

fn decimal_amount_to_cents(amount: Decimal) -> CatalogResult<i64> {
    let cents = (amount * Decimal::from(100)).round_dp(0);
    cents.to_i64().ok_or(CatalogError::PriceAmountOutOfRange)
}

async fn load_facets(
    pool: &PgPool,
    query: &CatalogSearchQuery,
    language: &str,
    trigram_threshold: f64,
) -> CatalogResult<CatalogFacets> {
    let categories = load_facet_rows(
        pool,
        query,
        language,
        trigram_threshold,
        "SELECT mc.code AS key, mc.name AS label, COUNT(1)::bigint AS count",
        " GROUP BY 1, 2 ORDER BY count DESC LIMIT 20",
        Some(
            " JOIN catalog_product_categories cpc ON cpc.product_id = cp.id JOIN market_categories mc ON mc.id = cpc.category_id",
        ),
    )
    .await?;
    let tags = load_facet_rows(
        pool,
        query,
        language,
        trigram_threshold,
        "SELECT t.slug AS key, t.name AS label, COUNT(1)::bigint AS count",
        " GROUP BY 1, 2 ORDER BY count DESC LIMIT 20",
        Some(
            " JOIN catalog_product_tags cpt ON cpt.product_id = cp.id JOIN catalog_tags t ON t.id = cpt.tag_id",
        ),
    )
    .await?;
    let sellers = load_facet_rows(
        pool,
        query,
        language,
        trigram_threshold,
        "SELECT sp.public_slug AS key, sp.display_name AS label, COUNT(1)::bigint AS count",
        " GROUP BY 1, 2 ORDER BY count DESC LIMIT 20",
        None,
    )
    .await?;
    let delivery_modes = load_facet_rows(
        pool,
        query,
        language,
        trigram_threshold,
        "SELECT mode AS key, mode AS label, COUNT(1)::bigint AS count",
        " GROUP BY 1, 2 ORDER BY count DESC LIMIT 20",
        Some(", unnest(cp.delivery_modes) AS mode"),
    )
    .await?;
    let price_ranges = load_facet_rows(
        pool,
        query,
        language,
        trigram_threshold,
        "SELECT CASE WHEN COALESCE(cp.min_price_cents,0) = 0 THEN 'free' WHEN COALESCE(cp.min_price_cents,0) < 1000 THEN 'under_10' WHEN COALESCE(cp.min_price_cents,0) < 10000 THEN '10_100' ELSE '100_plus' END AS key, CASE WHEN COALESCE(cp.min_price_cents,0) = 0 THEN 'free' WHEN COALESCE(cp.min_price_cents,0) < 1000 THEN 'under_10' WHEN COALESCE(cp.min_price_cents,0) < 10000 THEN '10_100' ELSE '100_plus' END AS label, COUNT(1)::bigint AS count",
        " GROUP BY 1, 2 ORDER BY count DESC LIMIT 20",
        None,
    )
    .await?;
    let quality_ranges = load_facet_rows(
        pool,
        query,
        language,
        trigram_threshold,
        "SELECT CASE WHEN COALESCE(cp.quality_score,0) >= 90 THEN '90_plus' WHEN COALESCE(cp.quality_score,0) >= 75 THEN '75_89' WHEN COALESCE(cp.quality_score,0) >= 60 THEN '60_74' ELSE 'under_60' END AS key, CASE WHEN COALESCE(cp.quality_score,0) >= 90 THEN '90_plus' WHEN COALESCE(cp.quality_score,0) >= 75 THEN '75_89' WHEN COALESCE(cp.quality_score,0) >= 60 THEN '60_74' ELSE 'under_60' END AS label, COUNT(1)::bigint AS count",
        " GROUP BY 1, 2 ORDER BY count DESC LIMIT 20",
        None,
    )
    .await?;
    let chain_verified = load_facet_rows(
        pool,
        query,
        language,
        trigram_threshold,
        "SELECT CASE WHEN cp.chain_verified THEN 'true' ELSE 'false' END AS key, CASE WHEN cp.chain_verified THEN 'verified' ELSE 'unverified' END AS label, COUNT(1)::bigint AS count",
        " GROUP BY 1, 2 ORDER BY count DESC",
        None,
    )
    .await?;

    Ok(CatalogFacets {
        categories: rows_to_facet_buckets(categories)?,
        tags: rows_to_facet_buckets(tags)?,
        sellers: rows_to_facet_buckets(sellers)?,
        delivery_modes: rows_to_facet_buckets(delivery_modes)?,
        price_ranges: rows_to_facet_buckets(price_ranges)?,
        quality_ranges: rows_to_facet_buckets(quality_ranges)?,
        chain_verified: rows_to_facet_buckets(chain_verified)?,
    })
}

async fn load_facet_rows(
    pool: &PgPool,
    query: &CatalogSearchQuery,
    language: &str,
    trigram_threshold: f64,
    select_sql: &str,
    tail_sql: &str,
    from_extra_sql: Option<&str>,
) -> CatalogResult<Vec<PgRow>> {
    let mut builder = QueryBuilder::<Postgres>::new(select_sql);
    append_catalog_search_scope(
        &mut builder,
        query,
        language,
        trigram_threshold,
        from_extra_sql,
    );
    builder.push(tail_sql);
    builder.build().fetch_all(pool).await.map_err(|err| {
        error!(error = %err, "catalog facet query failed");
        map_db_error(err)
    })
}

fn append_catalog_search_scope(
    builder: &mut QueryBuilder<'_, Postgres>,
    query: &CatalogSearchQuery,
    language: &str,
    trigram_threshold: f64,
    from_extra_sql: Option<&str>,
) {
    builder.push(
        r#"
        FROM catalog_products cp
        JOIN catalog_search_documents sd ON sd.catalog_product_id = cp.id
        JOIN seller_public_profiles sp ON sp.seller_id = cp.seller_id
        "#,
    );
    if let Some(extra) = from_extra_sql {
        builder.push(extra);
    }
    builder.push(
        r#"
       WHERE cp.status = 'published'
         AND cp.visibility = 'public'
         AND sp.status = 'active'
        "#,
    );

    if let Some(q) = &query.q {
        let q = q.trim();
        if !q.is_empty() {
            builder.push(" AND (");
            builder.push("sd.search_vector @@ plainto_tsquery(");
            builder.push_bind(language.to_string());
            builder.push("::regconfig, ");
            builder.push_bind(q.to_string());
            builder.push(") OR sd.search_text ILIKE ");
            builder.push_bind(format!("%{q}%"));
            builder.push(" OR similarity(sd.search_text, ");
            builder.push_bind(q.to_string());
            builder.push(") >= ");
            builder.push_bind(trigram_threshold);
            builder.push(")");
        }
    }
    if let Some(category) = &query.category {
        builder.push(" AND EXISTS (SELECT 1 FROM catalog_product_categories cpc JOIN market_categories mc ON mc.id = cpc.category_id WHERE cpc.product_id = cp.id AND (mc.code = ");
        builder.push_bind(category.to_string());
        builder.push(" OR mc.name = ");
        builder.push_bind(category.to_string());
        builder.push("))");
    }
    if !query.tags.is_empty() {
        builder.push(" AND sd.tags && ");
        builder.push_bind(query.tags.clone());
    }
    if let Some(seller) = &query.seller {
        builder.push(" AND (sp.public_slug = ");
        builder.push_bind(seller.to_string());
        builder.push(" OR sp.display_name ILIKE ");
        builder.push_bind(format!("%{seller}%"));
        builder.push(")");
    }
    if let Some(mode) = &query.delivery_mode {
        builder.push(" AND ");
        builder.push_bind(mode.to_string());
        builder.push(" = ANY(cp.delivery_modes)");
    }
    if let Some(v) = query.price_min {
        builder.push(" AND COALESCE(cp.min_price_cents, 0) >= ");
        builder.push_bind(v);
    }
    if let Some(v) = query.price_max {
        builder.push(" AND COALESCE(cp.max_price_cents, 0) <= ");
        builder.push_bind(v);
    }
    if let Some(v) = query.quality_min {
        builder.push(" AND COALESCE(cp.quality_score, 0) >= ");
        builder.push_bind(v);
    }
    if let Some(v) = query.chain_verified {
        builder.push(" AND cp.chain_verified = ");
        builder.push_bind(v);
    }
    if let Some(v) = query.sample_available {
        builder.push(" AND cp.sample_available = ");
        builder.push_bind(v);
    }
    if let Some(v) = query.preview_available {
        builder.push(" AND cp.preview_available = ");
        builder.push_bind(v);
    }
    if let Some(v) = &query.data_region {
        builder.push(" AND cp.data_region = ");
        builder.push_bind(v.to_string());
    }
    if let Some(v) = &query.data_update_frequency {
        builder.push(" AND cp.data_update_frequency = ");
        builder.push_bind(v.to_string());
    }
}

fn rows_to_facet_buckets(rows: Vec<PgRow>) -> CatalogResult<Vec<CatalogFacetBucket>> {
    rows.into_iter()
        .map(|row| {
            Ok(CatalogFacetBucket {
                key: row.try_get("key").map_err(map_db_error)?,
                label: row.try_get("label").map_err(map_db_error)?,
                count: row.try_get("count").unwrap_or_default(),
            })
        })
        .collect()
}

fn catalog_product_detail_cache_key(env: &str, slug: &str) -> String {
    format!("hermes:{env}:catalog:product_detail:{slug}")
}

fn catalog_product_detail_cache_key_by_product_id(env: &str, product_id: Uuid) -> String {
    format!("hermes:{env}:catalog:product_detail:{product_id}")
}

fn catalog_search_cache_key(env: &str, query: &CatalogSearchQuery) -> String {
    let hash = Sha256::digest(
        serde_json::to_vec(query).unwrap_or_else(|_| format!("{query:?}").into_bytes()),
    );
    format!("hermes:{env}:catalog:search:{:x}", hash)
}

fn catalog_categories_cache_key(env: &str) -> String {
    format!("hermes:{env}:catalog:categories:tree")
}

fn catalog_facets_cache_key(env: &str, query: &CatalogSearchQuery) -> String {
    let key_payload = serde_json::json!({
        "q": query.q,
        "category": query.category,
        "tags": query.tags,
        "seller": query.seller,
        "delivery_mode": query.delivery_mode,
        "price_min": query.price_min,
        "price_max": query.price_max,
        "quality_min": query.quality_min,
        "chain_verified": query.chain_verified,
        "sample_available": query.sample_available,
        "preview_available": query.preview_available,
        "data_region": query.data_region,
        "data_update_frequency": query.data_update_frequency,
    });
    let hash = Sha256::digest(
        serde_json::to_vec(&key_payload)
            .unwrap_or_else(|_| format!("{key_payload:?}").into_bytes()),
    );
    format!("hermes:{env}:catalog:facets:{:x}", hash)
}

fn catalog_tags_cache_key(env: &str, tag_type: Option<&str>) -> String {
    match tag_type.filter(|v| !v.trim().is_empty()) {
        Some(tag_type) => format!("hermes:{env}:catalog:tags:popular:{tag_type}"),
        None => format!("hermes:{env}:catalog:tags:popular"),
    }
}

fn catalog_seller_cache_key(env: &str, seller_public_slug: &str) -> String {
    format!("hermes:{env}:catalog:seller:{seller_public_slug}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{BillingModel, DeliveryMode, LicenseScope};
    use std::collections::HashMap;
    use time::Duration;

    fn sample_product_card(public_slug: &str, seller_id: Uuid) -> CatalogProductCard {
        CatalogProductCard {
            id: Uuid::now_v7(),
            listing_id: Uuid::now_v7(),
            public_slug: public_slug.to_string(),
            title: "sample".to_string(),
            subtitle: None,
            summary: "summary".to_string(),
            description: None,
            seller_id,
            seller_public_slug: Some("seller-a".to_string()),
            seller_display_name: Some("Seller A".to_string()),
            asset_id: Uuid::now_v7(),
            asset_version_id: Some(Uuid::now_v7()),
            category_ids: vec![],
            tag_slugs: vec![],
            delivery_modes: vec!["download".to_string()],
            data_domain: Some("finance".to_string()),
            data_region: Some("cn".to_string()),
            data_update_frequency: Some("daily".to_string()),
            quality_score: Some(0.9),
            quality_grade: Some("A".to_string()),
            chain_verified: true,
            sample_available: true,
            preview_available: true,
            min_price_cents: Some(100),
            max_price_cents: Some(200),
            currency: "CNY".to_string(),
            sales_plan_count: 1,
            popularity_score: 0.1,
            sales_score: 0.1,
            trust_score: 0.1,
            published_at: Some(OffsetDateTime::now_utc()),
        }
    }

    fn sample_sales_plan(status: SalesPlanStatus, min: i32, max: Option<i32>) -> SalesPlanSummary {
        SalesPlanSummary {
            id: Uuid::now_v7(),
            listing_id: Uuid::now_v7(),
            seller_id: Uuid::now_v7(),
            asset_id: Uuid::now_v7(),
            asset_version_id: Uuid::now_v7(),
            name: "standard".to_string(),
            description: None,
            status,
            billing_model: BillingModel::OneTime,
            license_scope: LicenseScope::DownloadOnce,
            delivery_mode: DeliveryMode::Download,
            currency: "CNY".to_string(),
            price_amount: "99.00".to_string(),
            valid_days: Some(30),
            download_limit: Some(1),
            api_call_limit: Some(0),
            api_rate_limit_per_minute: Some(0),
            min_purchase_quantity: min,
            max_purchase_quantity: max,
            terms: json!({"license":"standard"}),
            active_version_no: 1,
            active_version_id: Some(Uuid::now_v7()),
            activated_at: Some(OffsetDateTime::now_utc()),
            paused_at: None,
            archived_at: None,
            created_at: OffsetDateTime::now_utc(),
            updated_at: OffsetDateTime::now_utc(),
        }
    }

    fn sample_listing_context(status: &str) -> ListingContext {
        ListingContext {
            id: Uuid::now_v7(),
            title: "title".to_string(),
            summary: "summary".to_string(),
            description: None,
            category_id: None,
            tags: vec![],
            visibility: "public".to_string(),
            status: status.to_string(),
            review_status: "approved".to_string(),
            asset_review_status: Some("approved".to_string()),
            asset_status: Some("approved".to_string()),
            asset_version_status: Some("approved".to_string()),
            data_domain: None,
            data_region: None,
            data_update_frequency: None,
            data_time_coverage: json!({}),
            quality_score: None,
            quality_grade: None,
            delivery_modes: vec!["download".to_string()],
            min_price_cents: Some(1),
            max_price_cents: Some(2),
            currency: "CNY".to_string(),
            sample_available: false,
            preview_available: false,
            updated_at: OffsetDateTime::now_utc(),
        }
    }

    fn sample_index_job(source_type: &str) -> CatalogIndexJobSummary {
        CatalogIndexJobSummary {
            id: Uuid::now_v7(),
            product_id: None,
            source_type: source_type.to_string(),
            source_id: Uuid::now_v7(),
            job_type: "upsert_product".to_string(),
            status: "pending".to_string(),
            priority: 100,
            idempotency_key: "k".to_string(),
            scheduled_at: OffsetDateTime::now_utc(),
            locked_by: None,
            locked_until: None,
            attempts: 0,
            max_attempts: 3,
            last_error: None,
            created_at: OffsetDateTime::now_utc(),
            updated_at: OffsetDateTime::now_utc(),
        }
    }

    #[test]
    fn public_catalog_slug_includes_seller_title_and_id() {
        let id = Uuid::parse_str("019e4f18-2eb7-75d2-8fbb-21141c3de9b8").expect("valid uuid");
        let slug = CatalogService::public_catalog_slug("GDP Data 2026", "Seller Team", id);
        assert!(slug.starts_with("seller-team-gdp-data-2026-"));
        assert!(slug.ends_with(&id.simple().to_string()));
    }

    #[test]
    fn public_catalog_slug_falls_back_to_uuid_when_inputs_non_alnum() {
        let id = Uuid::parse_str("019e4f18-2eb7-75d2-8fbb-21141c3de9b8").expect("valid uuid");
        let slug = CatalogService::public_catalog_slug("___", "***", id);
        assert_eq!(slug, id.simple().to_string());
    }

    #[test]
    fn public_catalog_slug_changes_when_id_changes() {
        let slug_a = CatalogService::public_catalog_slug("same", "same", Uuid::now_v7());
        let slug_b = CatalogService::public_catalog_slug("same", "same", Uuid::now_v7());
        assert_ne!(slug_a, slug_b);
    }

    #[test]
    fn is_public_product_requires_all_conditions() {
        assert!(CatalogService::is_public_product(
            true, true, true, 1, true, true
        ));
        assert!(!CatalogService::is_public_product(
            false, true, true, 1, true, true
        ));
        assert!(!CatalogService::is_public_product(
            true, false, true, 1, true, true
        ));
        assert!(!CatalogService::is_public_product(
            true, true, false, 1, true, true
        ));
        assert!(!CatalogService::is_public_product(
            true, true, true, 0, true, true
        ));
        assert!(!CatalogService::is_public_product(
            true, true, true, 1, false, true
        ));
        assert!(!CatalogService::is_public_product(
            true, true, true, 1, true, false
        ));
    }

    #[test]
    fn validate_purchase_intent_static_checks_cover_failure_paths() {
        let seller_id = Uuid::now_v7();
        let buyer_id = Uuid::now_v7();
        let mut product = sample_product_card("slug", seller_id);
        let mut plan = sample_sales_plan(SalesPlanStatus::Active, 1, Some(3));

        product.public_slug.clear();
        assert!(matches!(
            validate_purchase_intent_static_checks(&product, &plan, buyer_id, 1),
            Err(CatalogError::PublicProductNotFound)
        ));

        product.public_slug = "slug".to_string();
        plan.status = SalesPlanStatus::Paused;
        assert!(matches!(
            validate_purchase_intent_static_checks(&product, &plan, buyer_id, 1),
            Err(CatalogError::PurchaseSalesPlanInactive)
        ));

        plan.status = SalesPlanStatus::Active;
        assert!(matches!(
            validate_purchase_intent_static_checks(&product, &plan, seller_id, 1),
            Err(CatalogError::PurchaseSelfForbidden)
        ));

        assert!(matches!(
            validate_purchase_intent_static_checks(&product, &plan, buyer_id, 0),
            Err(CatalogError::PurchaseQuantityBelowMin)
        ));

        assert!(matches!(
            validate_purchase_intent_static_checks(&product, &plan, buyer_id, 5),
            Err(CatalogError::PurchaseQuantityExceedsMax)
        ));

        assert!(
            validate_purchase_intent_static_checks(&product, &plan, buyer_id, 2).is_ok(),
            "valid static checks should pass"
        );
    }

    #[test]
    fn is_purchase_email_verified_requires_time_after_epoch() {
        assert!(!is_purchase_email_verified(OffsetDateTime::UNIX_EPOCH));
        assert!(!is_purchase_email_verified(
            OffsetDateTime::UNIX_EPOCH - Duration::seconds(1)
        ));
        assert!(is_purchase_email_verified(
            OffsetDateTime::UNIX_EPOCH + Duration::seconds(1)
        ));
    }

    #[test]
    fn derive_catalog_product_status_matches_listing_state() {
        assert_eq!(
            derive_catalog_product_status(true, "anything"),
            CatalogProductStatus::Published
        );
        assert_eq!(
            derive_catalog_product_status(false, "archived"),
            CatalogProductStatus::Archived
        );
        assert_eq!(
            derive_catalog_product_status(false, "force_unlisted"),
            CatalogProductStatus::Suspended
        );
        assert_eq!(
            derive_catalog_product_status(false, "active"),
            CatalogProductStatus::Hidden
        );
    }

    #[test]
    fn catalog_status_to_storage_text_is_stable() {
        assert_eq!(
            catalog_product_status_as_str(CatalogProductStatus::Published),
            "published"
        );
        assert_eq!(
            catalog_product_status_as_str(CatalogProductStatus::Suspended),
            "suspended"
        );
    }

    #[test]
    fn index_job_idempotency_key_is_deterministic_and_sensitive_to_inputs() {
        let source_id = Uuid::now_v7();
        let product_id = Some(Uuid::now_v7());
        let base = build_catalog_index_job_idempotency_key(
            product_id,
            "listing",
            source_id,
            "upsert_product",
            "publish",
        );
        let same = build_catalog_index_job_idempotency_key(
            product_id,
            "listing",
            source_id,
            "upsert_product",
            "publish",
        );
        let different_reason = build_catalog_index_job_idempotency_key(
            product_id,
            "listing",
            source_id,
            "upsert_product",
            "reindex",
        );
        assert_eq!(base, same);
        assert_ne!(base, different_reason);
    }

    #[test]
    fn claim_index_jobs_sql_keeps_skip_locked_locking_semantics() {
        assert!(
            CLAIM_INDEX_JOBS_SQL.contains("FOR UPDATE SKIP LOCKED"),
            "claim SQL must keep SKIP LOCKED for concurrent workers"
        );
    }

    #[test]
    fn snapshot_reason_for_job_maps_sources() {
        let listing = sample_listing_context("active");
        assert_eq!(
            snapshot_reason_for_job(&sample_index_job("quality_profile"), &listing),
            "quality_updated"
        );
        assert_eq!(
            snapshot_reason_for_job(&sample_index_job("sales_plan"), &listing),
            "sales_plan_updated"
        );
        assert_eq!(
            snapshot_reason_for_job(&sample_index_job("chain_anchor"), &listing),
            "chain_proof_updated"
        );
        assert_eq!(
            snapshot_reason_for_job(&sample_index_job("listing"), &listing),
            "initial_publish"
        );
    }

    #[test]
    fn catalog_search_query_normalize_clamps_page_and_page_size() {
        let q = CatalogSearchQuery {
            page: 0,
            page_size: 10_000,
            ..CatalogSearchQuery::default()
        }
        .normalize(20, 100);
        assert_eq!(q.page, 1);
        assert_eq!(q.page_size, 100);

        let q2 = CatalogSearchQuery {
            page: -3,
            page_size: 0,
            ..CatalogSearchQuery::default()
        }
        .normalize(20, 100);
        assert_eq!(q2.page, 1);
        assert_eq!(q2.page_size, 20);
    }

    #[test]
    fn normalize_relevance_weights_auto_normalizes_to_one() {
        let weights = CatalogSearchRelevanceWeightsConfig {
            text: 4.0,
            trust: 2.0,
            freshness: 1.0,
            popularity: 1.0,
        };
        let (text, trust, freshness, popularity) = normalize_relevance_weights(&weights);
        let sum = text + trust + freshness + popularity;
        assert!((sum - 1.0).abs() < 1e-9);
        assert!(text > trust);
    }

    #[test]
    fn resolve_freshness_half_life_supports_normalized_keys() {
        let mut by_frequency = HashMap::new();
        by_frequency.insert("real-time".to_string(), 8);
        let freshness = CatalogSearchFreshnessConfig {
            default_half_life_hours: 168,
            min_half_life_hours: 1,
            max_half_life_hours: 8760,
            half_life_by_update_frequency: by_frequency,
        };
        assert_eq!(
            resolve_freshness_half_life_hours(&freshness, Some("REAL_TIME")),
            8
        );
        assert_eq!(
            resolve_freshness_half_life_hours(&freshness, Some("unknown")),
            168
        );
    }

    #[test]
    fn compute_freshness_score_is_one_at_reference_time() {
        let now = OffsetDateTime::now_utc();
        let score = compute_freshness_score(now, 24, now);
        assert!((score - 1.0).abs() < 1e-9);
    }

    #[test]
    fn compute_freshness_score_follows_half_life() {
        let now = OffsetDateTime::now_utc();
        let ref_at = now - time::Duration::hours(24);
        let score = compute_freshness_score(ref_at, 24, now);
        assert!((score - 0.5).abs() < 0.02);
    }

    #[test]
    fn collect_search_data_fields_deduplicates_and_normalizes() {
        let fields = vec![
            CatalogPreviewField {
                table_name: Some("main".to_string()),
                name: "City Name".to_string(),
                field_type: "utf8".to_string(),
                description: None,
            },
            CatalogPreviewField {
                table_name: Some("main".to_string()),
                name: "city-name".to_string(),
                field_type: "utf8".to_string(),
                description: None,
            },
            CatalogPreviewField {
                table_name: Some("main".to_string()),
                name: "Temperature".to_string(),
                field_type: "float64".to_string(),
                description: None,
            },
        ];
        let out = collect_search_data_fields(&fields, 10);
        assert_eq!(
            out,
            vec!["city-name".to_string(), "temperature".to_string()]
        );
    }

    #[test]
    fn collect_search_data_fields_respects_limit() {
        let fields = vec![
            CatalogPreviewField {
                table_name: None,
                name: "a".to_string(),
                field_type: "int64".to_string(),
                description: None,
            },
            CatalogPreviewField {
                table_name: None,
                name: "b".to_string(),
                field_type: "int64".to_string(),
                description: None,
            },
        ];
        let out = collect_search_data_fields(&fields, 1);
        assert_eq!(out, vec!["a".to_string()]);
    }
}
