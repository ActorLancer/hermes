use utoipa::OpenApi;

use super::ApiDocProvider;
use crate::routes::assets;

#[derive(OpenApi)]
#[openapi(
    paths(
        assets::create_asset,
        assets::list_assets,
        assets::get_asset,
        assets::update_asset,
        assets::create_version,
        assets::list_versions,
        assets::get_version,
        assets::create_upload_url,
        assets::complete_upload,
        assets::list_files,
        assets::list_ingestion_jobs,
        assets::list_tables,
        assets::get_table,
        assets::get_quality_profile,
        assets::submit_review,
        assets::get_review_status,
        assets::get_review_history,
        assets::cancel_review,
        assets::review_queue,
        assets::review_queue_alias,
        assets::get_review,
        assets::get_review_by_request_id,
        assets::approve_review,
        assets::reject_review,
        assets::request_changes_review,
        assets::request_changes_review_by_request_id,
        assets::suspend_asset,
        assets::list_public_assets,
        assets::get_public_asset,
        assets::get_public_quality_summary,
        assets::get_public_schema_summary,
    ),
    components(schemas(
        app_assets::CreateAssetRequest,
        app_assets::UpdateAssetRequest,
        app_assets::CreateAssetVersionRequest,
        app_assets::CreateUploadUrlRequest,
        assets::CompleteUploadRequestDto,
        app_assets::RejectReviewRequest,
        app_assets::RequestChangesReviewRequest,
        app_assets::AssetSummary,
        app_assets::AssetVersionSummary,
        app_assets::AssetFileSummary,
        app_assets::UploadUrlResponse,
        app_assets::IngestionJobSummary,
        app_assets::TableSummary,
        app_assets::QualityProfileSummary,
        app_assets::ReviewRecordSummary,
        app_assets::PublicAssetSummary,
    )),
    tags(
        (name = "assets", description = "Seller and admin data asset management APIs"),
        (name = "public-assets", description = "Public marketplace asset summary APIs"),
    )
)]
pub struct AssetsApiDoc;

impl ApiDocProvider for AssetsApiDoc {
    fn as_openapi(&self) -> utoipa::openapi::OpenApi {
        Self::openapi()
    }

    fn get_name(&self) -> &'static str {
        "AssetsApiDoc"
    }
}
