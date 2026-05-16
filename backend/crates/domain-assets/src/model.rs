use domain_kernel::{DomainError, DomainResult, Timestamp, TypedUuid, ensure_not_blank};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use crate::state::{
    AssetStatus, AssetVisibility, FileRole, FileUploadStatus, IngestionStatus, ReviewStatus,
    VersionStatus,
};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DataAsset {
    pub id: TypedUuid<DataAsset>,
    pub owner_user_id: Uuid,
    pub title: String,
    pub slug: String,
    pub description: Option<String>,
    pub category: Option<String>,
    pub tags: Vec<String>,
    pub visibility: AssetVisibility,
    pub status: AssetStatus,
    pub current_version_id: Option<Uuid>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

impl DataAsset {
    pub fn can_mutate_by(&self, user_id: Uuid) -> DomainResult<()> {
        if self.owner_user_id != user_id {
            return Err(DomainError::forbidden_like(
                "asset owner mismatch".to_string(),
            ));
        }
        Ok(())
    }

    pub fn submit_for_review(&mut self) -> DomainResult<()> {
        if !matches!(
            self.status,
            AssetStatus::ProfileReady | AssetStatus::ChangesRequested | AssetStatus::Rejected
        ) {
            return Err(DomainError::InvalidState {
                code: "asset.submit.invalid_state",
                message: format!(
                    "expected one of [profile_ready, changes_requested, rejected], got {}",
                    self.status
                ),
            });
        }
        self.status = AssetStatus::PendingReview;
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DataAssetVersion {
    pub id: TypedUuid<DataAssetVersion>,
    pub asset_id: Uuid,
    pub version_no: i32,
    pub version_label: Option<String>,
    pub status: VersionStatus,
    pub schema_fingerprint: Option<String>,
    pub content_fingerprint: Option<String>,
    pub raw_total_bytes: i64,
    pub parquet_total_bytes: i64,
    pub row_count: Option<i64>,
    pub table_count: Option<i32>,
    pub created_by: Uuid,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DataAssetFile {
    pub id: TypedUuid<DataAssetFile>,
    pub asset_id: Uuid,
    pub version_id: Uuid,
    pub owner_user_id: Uuid,
    pub original_filename: String,
    pub safe_filename: String,
    pub file_ext: Option<String>,
    pub declared_mime: Option<String>,
    pub detected_mime: Option<String>,
    pub detected_format: Option<String>,
    pub file_role: FileRole,
    pub size_bytes: Option<i64>,
    pub sha256: Option<String>,
    pub blake3: Option<String>,
    pub minio_bucket: String,
    pub minio_object_key: String,
    pub minio_etag: Option<String>,
    pub upload_status: FileUploadStatus,
    pub ingestion_status: IngestionStatus,
    pub created_at: Timestamp,
    pub uploaded_at: Option<Timestamp>,
    pub completed_at: Option<Timestamp>,
}

impl DataAssetFile {
    pub fn validate_minimal(&self) -> DomainResult<()> {
        ensure_not_blank("original_filename", &self.original_filename)?;
        ensure_not_blank("safe_filename", &self.safe_filename)?;
        ensure_not_blank("minio_bucket", &self.minio_bucket)?;
        ensure_not_blank("minio_object_key", &self.minio_object_key)?;
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DataAssetTable {
    pub id: TypedUuid<DataAssetTable>,
    pub asset_id: Uuid,
    pub version_id: Uuid,
    pub source_file_id: Uuid,
    pub table_name: String,
    pub display_name: Option<String>,
    pub source_path: Option<String>,
    pub source_sheet_name: Option<String>,
    pub table_kind: String,
    pub row_count: Option<i64>,
    pub column_count: Option<i32>,
    pub schema_json: Value,
    pub schema_fingerprint: Option<String>,
    pub status: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DataAssetTableColumn {
    pub id: TypedUuid<DataAssetTableColumn>,
    pub table_id: Uuid,
    pub ordinal: i32,
    pub original_name: String,
    pub canonical_name: String,
    pub arrow_type: String,
    pub nullable: bool,
    pub semantic_type: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IngestionJob {
    pub id: TypedUuid<IngestionJob>,
    pub asset_id: Uuid,
    pub version_id: Uuid,
    pub source_file_id: Uuid,
    pub job_type: String,
    pub status: IngestionStatus,
    pub attempt_count: i32,
    pub idempotency_key: String,
    pub input_format: Option<String>,
    pub parser_options: Value,
    pub schema_strategy: Option<String>,
    pub schema_json: Value,
    pub output_summary: Value,
    pub error_code: Option<String>,
    pub error_message: Option<String>,
    pub started_at: Option<Timestamp>,
    pub finished_at: Option<Timestamp>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QualityProfile {
    pub id: TypedUuid<QualityProfile>,
    pub asset_id: Uuid,
    pub version_id: Uuid,
    pub table_id: Uuid,
    pub overall_score: Option<f64>,
    pub profile_json: Value,
    pub generated_at: Timestamp,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReviewRecord {
    pub id: TypedUuid<ReviewRecord>,
    pub asset_id: Uuid,
    pub version_id: Uuid,
    pub reviewer_user_id: Uuid,
    pub review_status: ReviewStatus,
    pub review_comment: Option<String>,
    pub rejection_reason: Option<String>,
    pub submitted_at: Option<Timestamp>,
    pub reviewed_at: Option<Timestamp>,
}

trait DomainErrorExt {
    fn forbidden_like(msg: String) -> Self;
}

impl DomainErrorExt for DomainError {
    fn forbidden_like(msg: String) -> Self {
        DomainError::InvariantViolation {
            code: "asset.forbidden",
            message: msg,
        }
    }
}
