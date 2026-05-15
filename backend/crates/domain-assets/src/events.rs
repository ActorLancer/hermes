use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Typed domain events for the data asset lifecycle.
/// These replace hardcoded JSON payloads in outbox writing code
/// to provide compile-time guarantees on event schema.

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DataAssetFileUploadedV1 {
    pub file_id: Uuid,
    pub asset_id: Uuid,
    pub version_id: Uuid,
    pub owner_user_id: Uuid,
    pub minio_bucket: String,
    pub minio_object_key: String,
    pub minio_etag: Option<String>,
    pub sha256: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DataAssetFileUploadCompletedV1 {
    pub asset_id: Uuid,
    pub version_id: Uuid,
    pub file_id: Uuid,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DataAssetIngestionStartedV1 {
    pub asset_id: Uuid,
    pub version_id: Uuid,
    pub file_id: Uuid,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DataAssetIngestionFailedV1 {
    pub asset_id: Uuid,
    pub version_id: Uuid,
    pub file_id: Uuid,
    pub error_code: String,
    pub error_message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DataAssetFileStandardizedV1 {
    pub asset_id: Uuid,
    pub version_id: Uuid,
    pub table_id: Uuid,
    pub schema_fingerprint: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DataAssetIcebergTableRegisteredV1 {
    pub asset_id: Uuid,
    pub version_id: Uuid,
    pub table_id: Uuid,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DataAssetProfileGeneratedV1 {
    pub asset_id: Uuid,
    pub version_id: Uuid,
    pub table_id: Uuid,
    pub file_id: Uuid,
    pub bucket: String,
    pub object_key: String,
    pub detected_format: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DataAssetReviewSubmittedV1 {
    pub asset_id: Uuid,
    pub version_id: Uuid,
    pub owner_user_id: Uuid,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DataAssetReviewApprovedV1 {
    pub asset_id: Uuid,
    pub version_id: Uuid,
    pub reviewer_user_id: Uuid,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DataAssetReviewRejectedV1 {
    pub asset_id: Uuid,
    pub version_id: Uuid,
    pub reviewer_user_id: Uuid,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn event_serde_roundtrip() {
        let evt = DataAssetFileUploadedV1 {
            file_id: Uuid::now_v7(),
            asset_id: Uuid::now_v7(),
            version_id: Uuid::now_v7(),
            owner_user_id: Uuid::now_v7(),
            minio_bucket: "hermes-raw".to_string(),
            minio_object_key: "test/file.csv".to_string(),
            minio_etag: Some("abc123".to_string()),
            sha256: Some("deadbeef".to_string()),
        };
        let json = serde_json::to_value(&evt).expect("serialize");
        let roundtripped: DataAssetFileUploadedV1 =
            serde_json::from_value(json).expect("deserialize");
        assert_eq!(roundtripped.file_id, evt.file_id);
        assert_eq!(roundtripped.minio_bucket, "hermes-raw");

        let ingestion_failed = DataAssetIngestionFailedV1 {
            asset_id: Uuid::now_v7(),
            version_id: Uuid::now_v7(),
            file_id: Uuid::now_v7(),
            error_code: "PARSE_ERROR".to_string(),
            error_message: "invalid CSV".to_string(),
        };
        let json = serde_json::to_string(&ingestion_failed).expect("serialize");
        assert!(json.contains("PARSE_ERROR"));
    }

    #[test]
    fn profile_generated_event_includes_all_fields() {
        let evt = DataAssetProfileGeneratedV1 {
            asset_id: Uuid::now_v7(),
            version_id: Uuid::now_v7(),
            table_id: Uuid::now_v7(),
            file_id: Uuid::now_v7(),
            bucket: "hermes-raw".to_string(),
            object_key: "raw/data.csv".to_string(),
            detected_format: "csv".to_string(),
        };
        let json = serde_json::to_value(&evt).expect("serialize");
        assert_eq!(json["detected_format"], "csv");
    }
}
