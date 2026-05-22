use utoipa::OpenApi;

use super::ApiDocProvider;
use crate::routes::catalog;

#[derive(OpenApi)]
#[openapi(
    paths(
        catalog::list_public_products,
        catalog::get_public_product_detail,
        catalog::list_public_categories,
        catalog::list_public_tags,
        catalog::get_public_facets,
        catalog::get_public_seller_profile,
        catalog::create_purchase_intent,
        catalog::list_me_marketplace_favorites,
        catalog::add_me_marketplace_favorite,
        catalog::remove_me_marketplace_favorite,
        catalog::list_me_marketplace_recently_viewed,
        catalog::list_seller_marketplace_products,
        catalog::get_seller_marketplace_product,
        catalog::get_seller_marketplace_product_metrics,
        catalog::refresh_seller_marketplace_product_index,
        catalog::get_seller_public_profile,
        catalog::upsert_seller_public_profile,
        catalog::list_admin_catalog_products,
        catalog::get_admin_catalog_product,
        catalog::hide_admin_catalog_product,
        catalog::restore_admin_catalog_product,
        catalog::refresh_admin_catalog_product_index,
        catalog::list_admin_catalog_index_jobs,
        catalog::retry_admin_catalog_index_job,
        catalog::list_admin_catalog_categories,
        catalog::create_admin_catalog_category,
        catalog::update_admin_catalog_category,
        catalog::list_admin_catalog_tags,
        catalog::create_admin_catalog_tag,
        catalog::update_admin_catalog_tag,
        catalog::list_admin_catalog_curations,
        catalog::create_admin_catalog_curation,
        catalog::update_admin_catalog_curation,
        catalog::delete_admin_catalog_curation,
    ),
    components(schemas(
        app_marketplace::CatalogSearchResponse,
        app_marketplace::CatalogProductCard,
        app_marketplace::CatalogProductDetail,
        app_marketplace::CatalogFacets,
        app_marketplace::CatalogCategorySummary,
        app_marketplace::CatalogTagSummary,
        app_marketplace::CatalogSellerPublicProfile,
        app_marketplace::CatalogMarketplaceMetrics,
        app_marketplace::CatalogPurchaseIntentRequest,
        app_marketplace::CatalogPurchaseIntentResponse,
        app_marketplace::CatalogPurchasePriceSnapshot,
        app_marketplace::CatalogPurchaseIntentNext,
        app_marketplace::CatalogFavoriteSummary,
        app_marketplace::CatalogRecentlyViewedSummary,
        app_marketplace::CatalogIndexJobSummary,
        app_marketplace::CatalogCurationSummary,
        app_marketplace::CatalogHideProductRequest,
        app_marketplace::CatalogRestoreProductRequest,
        app_marketplace::CatalogPublicProfileUpsertRequest,
        catalog::CatalogProductsQuery,
        catalog::CatalogTagsQuery,
        catalog::HashStatusQuery,
        catalog::AdminCatalogCategoryUpsertRequest,
        catalog::AdminCatalogTagUpsertRequest,
        catalog::AdminCatalogCurationUpsertRequest,
    )),
    tags(
        (name = "catalog-public", description = "Public catalog/marketplace APIs"),
        (name = "catalog-purchase", description = "Purchase intent APIs"),
        (name = "catalog-me", description = "Authenticated user marketplace APIs"),
        (name = "catalog-seller", description = "Seller marketplace APIs"),
        (name = "catalog-admin", description = "Admin catalog operations"),
    )
)]
pub struct CatalogApiDoc;

impl ApiDocProvider for CatalogApiDoc {
    fn as_openapi(&self) -> utoipa::openapi::OpenApi {
        Self::openapi()
    }

    fn get_name(&self) -> &'static str {
        "CatalogApiDoc"
    }
}
