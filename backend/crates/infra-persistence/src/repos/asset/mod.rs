mod repository_impl;

use async_trait::async_trait;
use rust_decimal::Decimal;
use sha2::{Digest, Sha256};
use sqlx::Row;
use time::OffsetDateTime;
use uuid::Uuid;

use app_assets::{
    AdminReviewRecordSummary, AppAssetError, AppAssetResult, AssetFileSummary, AssetRepository,
    AssetSummary, AssetVersionSummary, BillingModel, ChangeRequirementItem, CompleteAssetFileInput,
    CreateListingRequest, CreateSalesPlanRequest, DeliveryMode, IngestionJobSummary, LicenseScope,
    ListListingsFilter, ListingEventSummary, ListingStatus, ListingSummary, ListingVisibility,
    NewAssetFileInput, NewAssetInput, NewAssetVersionInput, PublicAssetSummary,
    QualityProfileSummary, RestoreListingRequest, ReviewHistoryItem, ReviewRecordSummary,
    ReviewStatusCurrent, ReviewStatusSummary, SalesPlanStatus, SalesPlanSummary, TableSummary,
    UpdateListingRequest, UpdateSalesPlanRequest,
};

use crate::repos::common::errors::map_asset_error;
use crate::repos::repository::SqlxAuthRepositories;

fn normalize_optional_non_empty(value: Option<String>) -> Option<String> {
    value
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

pub(crate) fn derive_change_decision_reason(
    reason: Option<String>,
    comment: Option<String>,
) -> String {
    reason
        .or(comment)
        .unwrap_or_else(|| "See change requirements".to_string())
}

pub(crate) fn build_change_requirements_payload(
    reason: Option<String>,
    change_requirements: &[ChangeRequirementItem],
) -> serde_json::Value {
    serde_json::json!({
        "reason": reason,
        "requirements": change_requirements,
    })
}

fn optional_uuid_from_string(value: &Option<String>) -> Option<Uuid> {
    value.as_deref().and_then(|raw| Uuid::parse_str(raw).ok())
}

fn row_to_asset_summary(row: &sqlx::postgres::PgRow) -> AppAssetResult<AssetSummary> {
    let tags: sqlx::types::Json<Vec<String>> =
        row.try_get("tags").map_err(|_| AppAssetError::Internal)?;
    Ok(AssetSummary {
        id: row.try_get("id").map_err(|_| AppAssetError::Internal)?,
        owner_user_id: row
            .try_get("owner_user_id")
            .map_err(|_| AppAssetError::Internal)?,
        title: row.try_get("title").map_err(|_| AppAssetError::Internal)?,
        slug: row.try_get("slug").map_err(|_| AppAssetError::Internal)?,
        description: row
            .try_get("description")
            .map_err(|_| AppAssetError::Internal)?,
        category: row
            .try_get("category")
            .map_err(|_| AppAssetError::Internal)?,
        tags: tags.0,
        visibility: row
            .try_get("visibility")
            .map_err(|_| AppAssetError::Internal)?,
        status: row.try_get("status").map_err(|_| AppAssetError::Internal)?,
        current_version_id: row
            .try_get("current_version_id")
            .map_err(|_| AppAssetError::Internal)?,
        created_at: row
            .try_get("created_at")
            .map_err(|_| AppAssetError::Internal)?,
        updated_at: row
            .try_get("updated_at")
            .map_err(|_| AppAssetError::Internal)?,
    })
}

fn row_to_version_summary(row: &sqlx::postgres::PgRow) -> AppAssetResult<AssetVersionSummary> {
    Ok(AssetVersionSummary {
        id: row.try_get("id").map_err(|_| AppAssetError::Internal)?,
        asset_id: row
            .try_get("asset_id")
            .map_err(|_| AppAssetError::Internal)?,
        version_no: row
            .try_get("version_no")
            .map_err(|_| AppAssetError::Internal)?,
        version_label: row
            .try_get("version_label")
            .map_err(|_| AppAssetError::Internal)?,
        status: row.try_get("status").map_err(|_| AppAssetError::Internal)?,
        schema_fingerprint: row
            .try_get("schema_fingerprint")
            .map_err(|_| AppAssetError::Internal)?,
        content_fingerprint: row
            .try_get("content_fingerprint")
            .map_err(|_| AppAssetError::Internal)?,
        raw_total_bytes: row
            .try_get("raw_total_bytes")
            .map_err(|_| AppAssetError::Internal)?,
        parquet_total_bytes: row
            .try_get("parquet_total_bytes")
            .map_err(|_| AppAssetError::Internal)?,
        row_count: row
            .try_get("row_count")
            .map_err(|_| AppAssetError::Internal)?,
        table_count: row
            .try_get("table_count")
            .map_err(|_| AppAssetError::Internal)?,
        created_by: row
            .try_get("created_by")
            .map_err(|_| AppAssetError::Internal)?,
        created_at: row
            .try_get("created_at")
            .map_err(|_| AppAssetError::Internal)?,
        updated_at: row
            .try_get("updated_at")
            .map_err(|_| AppAssetError::Internal)?,
    })
}

fn row_to_file_summary(row: &sqlx::postgres::PgRow) -> AppAssetResult<AssetFileSummary> {
    Ok(AssetFileSummary {
        id: row.try_get("id").map_err(|_| AppAssetError::Internal)?,
        asset_id: row
            .try_get("asset_id")
            .map_err(|_| AppAssetError::Internal)?,
        version_id: row
            .try_get("version_id")
            .map_err(|_| AppAssetError::Internal)?,
        owner_user_id: row
            .try_get("owner_user_id")
            .map_err(|_| AppAssetError::Internal)?,
        original_filename: row
            .try_get("original_filename")
            .map_err(|_| AppAssetError::Internal)?,
        safe_filename: row
            .try_get("safe_filename")
            .map_err(|_| AppAssetError::Internal)?,
        file_ext: row
            .try_get("file_ext")
            .map_err(|_| AppAssetError::Internal)?,
        declared_mime: row
            .try_get("declared_mime")
            .map_err(|_| AppAssetError::Internal)?,
        detected_mime: row
            .try_get("detected_mime")
            .map_err(|_| AppAssetError::Internal)?,
        detected_format: row
            .try_get("detected_format")
            .map_err(|_| AppAssetError::Internal)?,
        file_role: row
            .try_get("file_role")
            .map_err(|_| AppAssetError::Internal)?,
        size_bytes: row
            .try_get("size_bytes")
            .map_err(|_| AppAssetError::Internal)?,
        sha256: row.try_get("sha256").map_err(|_| AppAssetError::Internal)?,
        blake3: row.try_get("blake3").map_err(|_| AppAssetError::Internal)?,
        minio_bucket: row
            .try_get("minio_bucket")
            .map_err(|_| AppAssetError::Internal)?,
        minio_object_key: row
            .try_get("minio_object_key")
            .map_err(|_| AppAssetError::Internal)?,
        minio_etag: row
            .try_get("minio_etag")
            .map_err(|_| AppAssetError::Internal)?,
        upload_status: row
            .try_get("upload_status")
            .map_err(|_| AppAssetError::Internal)?,
        ingestion_status: row
            .try_get("ingestion_status")
            .map_err(|_| AppAssetError::Internal)?,
        created_at: row
            .try_get("created_at")
            .map_err(|_| AppAssetError::Internal)?,
        uploaded_at: row
            .try_get("uploaded_at")
            .map_err(|_| AppAssetError::Internal)?,
        completed_at: row
            .try_get("completed_at")
            .map_err(|_| AppAssetError::Internal)?,
    })
}

fn row_to_table_summary(row: &sqlx::postgres::PgRow) -> AppAssetResult<TableSummary> {
    Ok(TableSummary {
        id: row.try_get("id").map_err(|_| AppAssetError::Internal)?,
        table_name: row
            .try_get("table_name")
            .map_err(|_| AppAssetError::Internal)?,
        display_name: row
            .try_get("display_name")
            .map_err(|_| AppAssetError::Internal)?,
        row_count: row
            .try_get("row_count")
            .map_err(|_| AppAssetError::Internal)?,
        column_count: row
            .try_get("column_count")
            .map_err(|_| AppAssetError::Internal)?,
        schema_json: row
            .try_get("schema_json")
            .map_err(|_| AppAssetError::Internal)?,
    })
}

fn row_to_profile_summary(row: &sqlx::postgres::PgRow) -> AppAssetResult<QualityProfileSummary> {
    Ok(QualityProfileSummary {
        id: row.try_get("id").map_err(|_| AppAssetError::Internal)?,
        table_id: row
            .try_get("table_id")
            .map_err(|_| AppAssetError::Internal)?,
        row_count: row
            .try_get("row_count")
            .map_err(|_| AppAssetError::Internal)?,
        column_count: row
            .try_get("column_count")
            .map_err(|_| AppAssetError::Internal)?,
        file_count: row
            .try_get("file_count")
            .map_err(|_| AppAssetError::Internal)?,
        parquet_size_bytes: row
            .try_get("parquet_size_bytes")
            .map_err(|_| AppAssetError::Internal)?,
        raw_size_bytes: row
            .try_get("raw_size_bytes")
            .map_err(|_| AppAssetError::Internal)?,
        completeness_score: row
            .try_get("completeness_score")
            .map_err(|_| AppAssetError::Internal)?,
        uniqueness_score: row
            .try_get("uniqueness_score")
            .map_err(|_| AppAssetError::Internal)?,
        validity_score: row
            .try_get("validity_score")
            .map_err(|_| AppAssetError::Internal)?,
        consistency_score: row
            .try_get("consistency_score")
            .map_err(|_| AppAssetError::Internal)?,
        overall_score: row
            .try_get("overall_score")
            .map_err(|_| AppAssetError::Internal)?,
        profile_json: row
            .try_get("profile_json")
            .map_err(|_| AppAssetError::Internal)?,
        generated_at: row
            .try_get("generated_at")
            .map_err(|_| AppAssetError::Internal)?,
    })
}

fn row_to_job_summary(row: &sqlx::postgres::PgRow) -> AppAssetResult<IngestionJobSummary> {
    Ok(IngestionJobSummary {
        id: row.try_get("id").map_err(|_| AppAssetError::Internal)?,
        asset_id: row
            .try_get("asset_id")
            .map_err(|_| AppAssetError::Internal)?,
        version_id: row
            .try_get("version_id")
            .map_err(|_| AppAssetError::Internal)?,
        source_file_id: row
            .try_get("source_file_id")
            .map_err(|_| AppAssetError::Internal)?,
        job_type: row
            .try_get("job_type")
            .map_err(|_| AppAssetError::Internal)?,
        status: row.try_get("status").map_err(|_| AppAssetError::Internal)?,
        attempt_count: row
            .try_get("attempt_count")
            .map_err(|_| AppAssetError::Internal)?,
        idempotency_key: row
            .try_get("idempotency_key")
            .map_err(|_| AppAssetError::Internal)?,
        input_format: row
            .try_get("input_format")
            .map_err(|_| AppAssetError::Internal)?,
        output_summary: row
            .try_get("output_summary")
            .map_err(|_| AppAssetError::Internal)?,
        error_code: row
            .try_get("error_code")
            .map_err(|_| AppAssetError::Internal)?,
        error_message: row
            .try_get("error_message")
            .map_err(|_| AppAssetError::Internal)?,
        started_at: row
            .try_get("started_at")
            .map_err(|_| AppAssetError::Internal)?,
        finished_at: row
            .try_get("finished_at")
            .map_err(|_| AppAssetError::Internal)?,
        created_at: row
            .try_get("created_at")
            .map_err(|_| AppAssetError::Internal)?,
        updated_at: row
            .try_get("updated_at")
            .map_err(|_| AppAssetError::Internal)?,
    })
}

fn row_to_review_summary(row: &sqlx::postgres::PgRow) -> AppAssetResult<ReviewRecordSummary> {
    Ok(ReviewRecordSummary {
        id: row.try_get("id").map_err(|_| AppAssetError::Internal)?,
        asset_id: row
            .try_get("asset_id")
            .map_err(|_| AppAssetError::Internal)?,
        version_id: row
            .try_get("version_id")
            .map_err(|_| AppAssetError::Internal)?,
        reviewer_user_id: row
            .try_get("reviewer_user_id")
            .map_err(|_| AppAssetError::Internal)?,
        review_status: row
            .try_get("review_status")
            .map_err(|_| AppAssetError::Internal)?,
        review_comment: row
            .try_get("review_comment")
            .map_err(|_| AppAssetError::Internal)?,
        rejection_reason: row
            .try_get("rejection_reason")
            .map_err(|_| AppAssetError::Internal)?,
        submitted_at: row
            .try_get("submitted_at")
            .map_err(|_| AppAssetError::Internal)?,
        reviewed_at: row
            .try_get("reviewed_at")
            .map_err(|_| AppAssetError::Internal)?,
        created_at: row
            .try_get("created_at")
            .map_err(|_| AppAssetError::Internal)?,
    })
}

fn row_to_admin_review_summary(
    row: &sqlx::postgres::PgRow,
) -> AppAssetResult<AdminReviewRecordSummary> {
    Ok(AdminReviewRecordSummary {
        id: row.try_get("id").map_err(|_| AppAssetError::Internal)?,
        asset_id: row
            .try_get("asset_id")
            .map_err(|_| AppAssetError::Internal)?,
        version_id: row
            .try_get("version_id")
            .map_err(|_| AppAssetError::Internal)?,
        reviewer_user_id: row
            .try_get("reviewer_user_id")
            .map_err(|_| AppAssetError::Internal)?,
        review_status: row
            .try_get("review_status")
            .map_err(|_| AppAssetError::Internal)?,
        review_comment: row
            .try_get("review_comment")
            .map_err(|_| AppAssetError::Internal)?,
        rejection_reason: row
            .try_get("rejection_reason")
            .map_err(|_| AppAssetError::Internal)?,
        submitted_at: row
            .try_get("submitted_at")
            .map_err(|_| AppAssetError::Internal)?,
        reviewed_at: row
            .try_get("reviewed_at")
            .map_err(|_| AppAssetError::Internal)?,
        created_at: row
            .try_get("created_at")
            .map_err(|_| AppAssetError::Internal)?,
        review_round: row
            .try_get("review_round")
            .map_err(|_| AppAssetError::Internal)?,
        review_version: row
            .try_get("review_version")
            .map_err(|_| AppAssetError::Internal)?,
    })
}

fn row_to_review_history_item(row: &sqlx::postgres::PgRow) -> AppAssetResult<ReviewHistoryItem> {
    Ok(ReviewHistoryItem {
        review_request_id: row
            .try_get("review_request_id")
            .map_err(|_| AppAssetError::Internal)?,
        review_round: row
            .try_get("review_round")
            .map_err(|_| AppAssetError::Internal)?,
        status: row.try_get("status").map_err(|_| AppAssetError::Internal)?,
        submitted_at: row
            .try_get("submitted_at")
            .map_err(|_| AppAssetError::Internal)?,
        decided_at: row
            .try_get("decided_at")
            .map_err(|_| AppAssetError::Internal)?,
        decision_reason: row
            .try_get("decision_reason")
            .map_err(|_| AppAssetError::Internal)?,
    })
}

fn row_to_public_asset_summary(row: &sqlx::postgres::PgRow) -> AppAssetResult<PublicAssetSummary> {
    let tags: sqlx::types::Json<Vec<String>> =
        row.try_get("tags").map_err(|_| AppAssetError::Internal)?;
    Ok(PublicAssetSummary {
        id: row.try_get("id").map_err(|_| AppAssetError::Internal)?,
        slug: row.try_get("slug").map_err(|_| AppAssetError::Internal)?,
        title: row.try_get("title").map_err(|_| AppAssetError::Internal)?,
        description: row
            .try_get("description")
            .map_err(|_| AppAssetError::Internal)?,
        category: row
            .try_get("category")
            .map_err(|_| AppAssetError::Internal)?,
        tags: tags.0,
        version_no: row
            .try_get("version_no")
            .map_err(|_| AppAssetError::Internal)?,
        approved_at: row
            .try_get("approved_at")
            .map_err(|_| AppAssetError::Internal)?,
        quality_overall_score: row
            .try_get("quality_overall_score")
            .map_err(|_| AppAssetError::Internal)?,
    })
}

fn listing_status_as_str(v: &ListingStatus) -> &'static str {
    match v {
        ListingStatus::Draft => "draft",
        ListingStatus::Active => "active",
        ListingStatus::Paused => "paused",
        ListingStatus::Archived => "archived",
        ListingStatus::ForceUnlisted => "force_unlisted",
    }
}

fn listing_visibility_as_str(v: &ListingVisibility) -> &'static str {
    match v {
        ListingVisibility::Private => "private",
        ListingVisibility::Unlisted => "unlisted",
        ListingVisibility::Public => "public",
    }
}

fn sales_plan_status_as_str(v: &SalesPlanStatus) -> &'static str {
    match v {
        SalesPlanStatus::Draft => "draft",
        SalesPlanStatus::Active => "active",
        SalesPlanStatus::Paused => "paused",
        SalesPlanStatus::Archived => "archived",
    }
}

fn parse_price_amount_decimal(value: &str) -> AppAssetResult<Decimal> {
    let amount = value
        .parse::<Decimal>()
        .map_err(|_| AppAssetError::InvalidInput("invalid price_amount".to_string()))?;
    if amount.is_sign_negative() {
        return Err(AppAssetError::InvalidInput(
            "price_amount must be >= 0".to_string(),
        ));
    }
    Ok(amount)
}

fn decimal_to_price_string(value: Decimal) -> String {
    value.normalize().to_string()
}

fn billing_model_as_str(v: &BillingModel) -> &'static str {
    match v {
        BillingModel::OneTime => "one_time",
        BillingModel::Subscription => "subscription",
        BillingModel::UsageBased => "usage_based",
    }
}

fn license_scope_as_str(v: &LicenseScope) -> &'static str {
    match v {
        LicenseScope::DownloadOnce => "download_once",
        LicenseScope::TimeLimited => "time_limited",
        LicenseScope::ApiSubscription => "api_subscription",
        LicenseScope::UsageBased => "usage_based",
        LicenseScope::Hybrid => "hybrid",
    }
}

fn delivery_mode_as_str(v: &DeliveryMode) -> &'static str {
    match v {
        DeliveryMode::Download => "download",
        DeliveryMode::Api => "api",
        DeliveryMode::DownloadAndApi => "download_and_api",
    }
}

pub(crate) fn validate_listing_transition(
    from: ListingStatus,
    to: ListingStatus,
) -> AppAssetResult<()> {
    let ok = matches!(
        (from, to),
        (ListingStatus::Draft, ListingStatus::Active)
            | (ListingStatus::Draft, ListingStatus::Archived)
            | (ListingStatus::Active, ListingStatus::Paused)
            | (ListingStatus::Active, ListingStatus::Archived)
            | (ListingStatus::Active, ListingStatus::ForceUnlisted)
            | (ListingStatus::Paused, ListingStatus::Active)
            | (ListingStatus::Paused, ListingStatus::Archived)
            | (ListingStatus::Paused, ListingStatus::ForceUnlisted)
            | (ListingStatus::ForceUnlisted, ListingStatus::Paused)
    );
    if ok {
        Ok(())
    } else {
        Err(AppAssetError::Unprocessable(
            "invalid listing status transition".to_string(),
        ))
    }
}

pub(crate) fn validate_sales_plan_transition(
    from: SalesPlanStatus,
    to: SalesPlanStatus,
) -> AppAssetResult<()> {
    let ok = matches!(
        (from, to),
        (SalesPlanStatus::Draft, SalesPlanStatus::Active)
            | (SalesPlanStatus::Draft, SalesPlanStatus::Archived)
            | (SalesPlanStatus::Active, SalesPlanStatus::Paused)
            | (SalesPlanStatus::Active, SalesPlanStatus::Archived)
            | (SalesPlanStatus::Paused, SalesPlanStatus::Active)
            | (SalesPlanStatus::Paused, SalesPlanStatus::Archived)
    );
    if ok {
        Ok(())
    } else {
        Err(AppAssetError::Unprocessable(
            "invalid sales plan status transition".to_string(),
        ))
    }
}

fn row_to_listing_summary(row: &sqlx::postgres::PgRow) -> AppAssetResult<ListingSummary> {
    let tags: Vec<String> = row.try_get("tags").map_err(|_| AppAssetError::Internal)?;
    Ok(ListingSummary {
        id: row.try_get("id").map_err(|_| AppAssetError::Internal)?,
        seller_id: row
            .try_get("seller_id")
            .map_err(|_| AppAssetError::Internal)?,
        asset_id: row
            .try_get("asset_id")
            .map_err(|_| AppAssetError::Internal)?,
        asset_version_id: row
            .try_get("asset_version_id")
            .map_err(|_| AppAssetError::Internal)?,
        title: row.try_get("title").map_err(|_| AppAssetError::Internal)?,
        slug: row.try_get("slug").map_err(|_| AppAssetError::Internal)?,
        summary: row
            .try_get("summary")
            .map_err(|_| AppAssetError::Internal)?,
        description: row
            .try_get("description")
            .map_err(|_| AppAssetError::Internal)?,
        visibility: row
            .try_get("visibility")
            .map_err(|_| AppAssetError::Internal)?,
        status: row.try_get("status").map_err(|_| AppAssetError::Internal)?,
        category_id: row
            .try_get("category_id")
            .map_err(|_| AppAssetError::Internal)?,
        tags,
        content_hash: row
            .try_get("content_hash")
            .map_err(|_| AppAssetError::Internal)?,
        metadata_hash: row
            .try_get("metadata_hash")
            .map_err(|_| AppAssetError::Internal)?,
        quality_report_hash: row
            .try_get("quality_report_hash")
            .map_err(|_| AppAssetError::Internal)?,
        published_at: row
            .try_get("published_at")
            .map_err(|_| AppAssetError::Internal)?,
        paused_at: row
            .try_get("paused_at")
            .map_err(|_| AppAssetError::Internal)?,
        archived_at: row
            .try_get("archived_at")
            .map_err(|_| AppAssetError::Internal)?,
        force_unlisted_at: row
            .try_get("force_unlisted_at")
            .map_err(|_| AppAssetError::Internal)?,
        force_unlisted_by: row
            .try_get("force_unlisted_by")
            .map_err(|_| AppAssetError::Internal)?,
        force_unlisted_reason: row
            .try_get("force_unlisted_reason")
            .map_err(|_| AppAssetError::Internal)?,
        created_at: row
            .try_get("created_at")
            .map_err(|_| AppAssetError::Internal)?,
        updated_at: row
            .try_get("updated_at")
            .map_err(|_| AppAssetError::Internal)?,
    })
}

fn row_to_sales_plan_summary(row: &sqlx::postgres::PgRow) -> AppAssetResult<SalesPlanSummary> {
    Ok(SalesPlanSummary {
        id: row.try_get("id").map_err(|_| AppAssetError::Internal)?,
        listing_id: row
            .try_get("listing_id")
            .map_err(|_| AppAssetError::Internal)?,
        seller_id: row
            .try_get("seller_id")
            .map_err(|_| AppAssetError::Internal)?,
        asset_id: row
            .try_get("asset_id")
            .map_err(|_| AppAssetError::Internal)?,
        asset_version_id: row
            .try_get("asset_version_id")
            .map_err(|_| AppAssetError::Internal)?,
        name: row.try_get("name").map_err(|_| AppAssetError::Internal)?,
        description: row
            .try_get("description")
            .map_err(|_| AppAssetError::Internal)?,
        status: row.try_get("status").map_err(|_| AppAssetError::Internal)?,
        billing_model: row
            .try_get("billing_model")
            .map_err(|_| AppAssetError::Internal)?,
        license_scope: row
            .try_get("license_scope")
            .map_err(|_| AppAssetError::Internal)?,
        delivery_mode: row
            .try_get("delivery_mode")
            .map_err(|_| AppAssetError::Internal)?,
        currency: row
            .try_get("currency")
            .map_err(|_| AppAssetError::Internal)?,
        price_amount: decimal_to_price_string(
            row.try_get("price_amount")
                .map_err(|_| AppAssetError::Internal)?,
        ),
        valid_days: row
            .try_get("valid_days")
            .map_err(|_| AppAssetError::Internal)?,
        download_limit: row
            .try_get("download_limit")
            .map_err(|_| AppAssetError::Internal)?,
        api_call_limit: row
            .try_get("api_call_limit")
            .map_err(|_| AppAssetError::Internal)?,
        api_rate_limit_per_minute: row
            .try_get("api_rate_limit_per_minute")
            .map_err(|_| AppAssetError::Internal)?,
        min_purchase_quantity: row
            .try_get("min_purchase_quantity")
            .map_err(|_| AppAssetError::Internal)?,
        max_purchase_quantity: row
            .try_get("max_purchase_quantity")
            .map_err(|_| AppAssetError::Internal)?,
        terms: row.try_get("terms").map_err(|_| AppAssetError::Internal)?,
        active_version_no: row
            .try_get("active_version_no")
            .map_err(|_| AppAssetError::Internal)?,
        active_version_id: row
            .try_get("active_version_id")
            .map_err(|_| AppAssetError::Internal)?,
        activated_at: row
            .try_get("activated_at")
            .map_err(|_| AppAssetError::Internal)?,
        paused_at: row
            .try_get("paused_at")
            .map_err(|_| AppAssetError::Internal)?,
        archived_at: row
            .try_get("archived_at")
            .map_err(|_| AppAssetError::Internal)?,
        created_at: row
            .try_get("created_at")
            .map_err(|_| AppAssetError::Internal)?,
        updated_at: row
            .try_get("updated_at")
            .map_err(|_| AppAssetError::Internal)?,
    })
}

fn row_to_listing_event_summary(
    row: &sqlx::postgres::PgRow,
) -> AppAssetResult<ListingEventSummary> {
    Ok(ListingEventSummary {
        id: row.try_get("id").map_err(|_| AppAssetError::Internal)?,
        listing_id: row
            .try_get("listing_id")
            .map_err(|_| AppAssetError::Internal)?,
        sales_plan_id: row
            .try_get("sales_plan_id")
            .map_err(|_| AppAssetError::Internal)?,
        actor_id: row
            .try_get("actor_id")
            .map_err(|_| AppAssetError::Internal)?,
        actor_role: row
            .try_get("actor_role")
            .map_err(|_| AppAssetError::Internal)?,
        action: row.try_get("action").map_err(|_| AppAssetError::Internal)?,
        from_status: row
            .try_get("from_status")
            .map_err(|_| AppAssetError::Internal)?,
        to_status: row
            .try_get("to_status")
            .map_err(|_| AppAssetError::Internal)?,
        comment: row
            .try_get("comment")
            .map_err(|_| AppAssetError::Internal)?,
        metadata: row
            .try_get("metadata")
            .map_err(|_| AppAssetError::Internal)?,
        created_at: row
            .try_get("created_at")
            .map_err(|_| AppAssetError::Internal)?,
    })
}
