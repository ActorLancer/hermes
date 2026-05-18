use app_assets::AppAssetError;

pub(crate) fn map_asset_error(err: sqlx::Error) -> AppAssetError {
    map_asset_error_message(&err.to_string())
}

pub(crate) fn map_asset_error_message(msg: &str) -> AppAssetError {
    if msg.contains("uq_data_asset_files_asset_version")
        || msg.contains("data_asset_files_asset_id_version_id_key")
    {
        AppAssetError::Conflict("upload already exists for this asset version".to_string())
    } else if msg.contains("data_assets_slug_key") {
        AppAssetError::Conflict("slug already exists".to_string())
    } else if msg.contains("uq_listings_slug") || msg.contains("listings_slug_key") {
        AppAssetError::Conflict("listing slug already exists".to_string())
    } else if msg.contains("uq_listings_one_active_per_asset_version") {
        AppAssetError::Conflict("active listing already exists for this asset version".to_string())
    } else if msg.contains("uq_listings_idempotency") {
        AppAssetError::Conflict("duplicate listing idempotency key".to_string())
    } else if msg.contains("uq_sales_plans_idempotency") {
        AppAssetError::Conflict("duplicate sales plan idempotency key".to_string())
    } else if msg.contains("uq_sales_plan_versions_plan_no") {
        AppAssetError::Conflict("duplicate sales plan version".to_string())
    } else if msg.contains("duplicate key value") {
        AppAssetError::Conflict("duplicate key".to_string())
    } else {
        AppAssetError::Internal
    }
}
