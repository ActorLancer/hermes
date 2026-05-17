use utoipa::OpenApi;

use super::ApiDocProvider;
use crate::routes::listings;

#[derive(OpenApi)]
#[openapi(
    paths(
        listings::create_listing,
        listings::update_listing,
        listings::list_seller_listings,
        listings::get_seller_listing,
        listings::publish_listing,
        listings::pause_listing,
        listings::archive_listing,
        listings::create_sales_plan,
        listings::list_seller_sales_plans,
        listings::update_sales_plan,
        listings::activate_sales_plan,
        listings::pause_sales_plan,
        listings::archive_sales_plan,
        listings::get_public_listing,
        listings::get_public_listing_sales_plans,
        listings::get_public_sales_plan,
        listings::list_admin_listings,
        listings::get_admin_listing,
        listings::list_admin_listing_events,
        listings::force_unlist_listing,
        listings::restore_listing,
    ),
    components(schemas(
        app_assets::CreateListingRequest,
        app_assets::UpdateListingRequest,
        app_assets::ChangeListingStatusRequest,
        app_assets::ForceUnlistRequest,
        app_assets::RestoreListingRequest,
        app_assets::CreateSalesPlanRequest,
        app_assets::UpdateSalesPlanRequest,
        app_assets::ListingSummary,
        app_assets::ListingEventSummary,
        app_assets::SalesPlanSummary,
        app_assets::ListingStatus,
        app_assets::ListingVisibility,
        app_assets::SalesPlanStatus,
        app_assets::BillingModel,
        app_assets::LicenseScope,
        app_assets::DeliveryMode,
        listings::SellerListQuery,
        listings::AdminListQuery,
    )),
    tags(
        (name = "listings", description = "Seller listing and sales plan APIs"),
        (name = "public-listings", description = "Public listing read APIs"),
        (name = "admin-listings", description = "Admin listing operations"),
    )
)]
pub struct ListingsApiDoc;

impl ApiDocProvider for ListingsApiDoc {
    fn as_openapi(&self) -> utoipa::openapi::OpenApi {
        Self::openapi()
    }

    fn get_name(&self) -> &'static str {
        "ListingsApiDoc"
    }
}
