use async_trait::async_trait;
use uuid::Uuid;

use app_assets::{AppAssetResult, AssetEventPublisher, FileUploadedEventInput};

use crate::repos::common::errors::map_asset_error;
use crate::repos::repository::SqlxAuthRepositories;

#[async_trait]
impl AssetEventPublisher for SqlxAuthRepositories {
    async fn publish_file_uploaded(&self, input: FileUploadedEventInput) -> AppAssetResult<()> {
        let event_id = Uuid::now_v7();
        let subject = format!("hermes.{}.file.uploaded.v1", self.nats_environment);
        let payload = serde_json::json!({
            "file_id": input.file_id,
            "asset_id": input.asset_id,
            "version_id": input.version_id,
            "owner_user_id": input.owner_user_id,
            "minio_bucket": input.minio_bucket,
            "minio_object_key": input.minio_object_key,
            "minio_etag": input.minio_etag,
            "sha256": input.sha256,
        });
        sqlx::query(
            r#"
            INSERT INTO outbox_events (
                id, event_type, event_version, subject, aggregate_type, aggregate_id, actor_user_id,
                payload, metadata, status, max_attempts, next_attempt_at, occurred_at, created_at, updated_at
            )
            VALUES (
                $1, 'DataAssetFileUploaded', 1, $2, 'data_asset', $3, $4,
                $5, '{}'::jsonb, 'pending', 10, NOW(), NOW(), NOW(), NOW()
            )
            "#,
        )
        .bind(event_id)
        .bind(subject)
        .bind(input.asset_id)
        .bind(input.owner_user_id)
        .bind(payload)
        .execute(&self.pool)
        .await
        .map_err(map_asset_error)?;
        Ok(())
    }

    async fn publish_review_submitted(
        &self,
        asset_id: Uuid,
        version_id: Uuid,
        owner_user_id: Uuid,
    ) -> AppAssetResult<()> {
        self.publish_simple_asset_event(
            "DataAssetReviewSubmitted",
            "asset.review.submitted.v1",
            asset_id,
            version_id,
            owner_user_id,
        )
        .await
    }

    async fn publish_review_approved(
        &self,
        asset_id: Uuid,
        version_id: Uuid,
        reviewer_user_id: Uuid,
    ) -> AppAssetResult<()> {
        self.publish_simple_asset_event(
            "DataAssetReviewApproved",
            "asset.review.approved.v1",
            asset_id,
            version_id,
            reviewer_user_id,
        )
        .await
    }

    async fn publish_review_rejected(
        &self,
        asset_id: Uuid,
        version_id: Uuid,
        reviewer_user_id: Uuid,
    ) -> AppAssetResult<()> {
        self.publish_simple_asset_event(
            "DataAssetReviewRejected",
            "asset.review.rejected.v1",
            asset_id,
            version_id,
            reviewer_user_id,
        )
        .await
    }

    async fn publish_file_upload_completed(
        &self,
        asset_id: Uuid,
        version_id: Uuid,
        file_id: Uuid,
    ) -> AppAssetResult<()> {
        self.publish_simple_asset_event(
            "DataAssetFileUploadCompleted",
            "asset.file.upload_completed.v1",
            asset_id,
            version_id,
            file_id,
        )
        .await
    }

    async fn publish_ingestion_started(
        &self,
        asset_id: Uuid,
        version_id: Uuid,
        file_id: Uuid,
    ) -> AppAssetResult<()> {
        self.publish_simple_asset_event(
            "DataAssetIngestionStarted",
            "asset.ingestion.started.v1",
            asset_id,
            version_id,
            file_id,
        )
        .await
    }

    async fn publish_ingestion_failed(
        &self,
        asset_id: Uuid,
        version_id: Uuid,
        file_id: Uuid,
        error_code: &str,
        error_message: &str,
    ) -> AppAssetResult<()> {
        let event_id = Uuid::now_v7();
        let subject = format!("hermes.{}.file.ingestion.failed.v1", self.nats_environment);
        let payload = serde_json::json!({
            "asset_id": asset_id,
            "version_id": version_id,
            "file_id": file_id,
            "error_code": error_code,
            "error_message": error_message,
        });
        sqlx::query(
            r#"
            INSERT INTO outbox_events (
                id, event_type, event_version, subject, aggregate_type, aggregate_id, actor_user_id,
                payload, metadata, status, max_attempts, next_attempt_at, occurred_at, created_at, updated_at
            )
            VALUES (
                $1, 'DataAssetIngestionFailed', 1, $2, 'data_asset_file', $3, '00000000-0000-0000-0000-000000000000',
                $4, '{}'::jsonb, 'pending', 10, NOW(), NOW(), NOW(), NOW()
            )
            "#,
        )
        .bind(event_id)
        .bind(subject)
        .bind(file_id)
        .bind(payload)
        .execute(&self.pool)
        .await
        .map_err(map_asset_error)?;
        Ok(())
    }

    async fn publish_file_standardized(
        &self,
        asset_id: Uuid,
        version_id: Uuid,
        table_id: Uuid,
        schema_fingerprint: &str,
    ) -> AppAssetResult<()> {
        let event_id = Uuid::now_v7();
        let subject = format!(
            "hermes.{}.asset.file.standardized.v1",
            self.nats_environment
        );
        let payload = serde_json::json!({
            "asset_id": asset_id,
            "version_id": version_id,
            "table_id": table_id,
            "schema_fingerprint": schema_fingerprint,
        });
        sqlx::query(
            r#"
            INSERT INTO outbox_events (
                id, event_type, event_version, subject, aggregate_type, aggregate_id, actor_user_id,
                payload, metadata, status, max_attempts, next_attempt_at, occurred_at, created_at, updated_at
            )
            VALUES (
                $1, 'DataAssetFileStandardized', 1, $2, 'data_asset_table', $3, '00000000-0000-0000-0000-000000000000',
                $4, '{}'::jsonb, 'pending', 10, NOW(), NOW(), NOW(), NOW()
            )
            "#,
        )
        .bind(event_id)
        .bind(subject)
        .bind(table_id)
        .bind(payload)
        .execute(&self.pool)
        .await
        .map_err(map_asset_error)?;
        Ok(())
    }

    async fn publish_iceberg_table_registered(
        &self,
        asset_id: Uuid,
        version_id: Uuid,
        table_id: Uuid,
    ) -> AppAssetResult<()> {
        self.publish_simple_asset_event(
            "DataAssetIcebergTableRegistered",
            "asset.iceberg.table_registered.v1",
            asset_id,
            version_id,
            table_id,
        )
        .await
    }
}

impl SqlxAuthRepositories {
    async fn publish_simple_asset_event(
        &self,
        event_type: &str,
        suffix: &str,
        asset_id: Uuid,
        version_id: Uuid,
        actor_user_id: Uuid,
    ) -> AppAssetResult<()> {
        let event_id = Uuid::now_v7();
        let subject = format!("hermes.{}.{}", self.nats_environment, suffix);
        let payload = serde_json::json!({
            "asset_id": asset_id,
            "version_id": version_id,
            "actor_user_id": actor_user_id,
        });
        sqlx::query(
            r#"
            INSERT INTO outbox_events (
                id, event_type, event_version, subject, aggregate_type, aggregate_id, actor_user_id,
                payload, metadata, status, max_attempts, next_attempt_at, occurred_at, created_at, updated_at
            )
            VALUES (
                $1, $2, 1, $3, 'data_asset', $4, $5,
                $6, '{}'::jsonb, 'pending', 10, NOW(), NOW(), NOW(), NOW()
            )
            "#,
        )
        .bind(event_id)
        .bind(event_type)
        .bind(subject)
        .bind(asset_id)
        .bind(actor_user_id)
        .bind(payload)
        .execute(&self.pool)
        .await
        .map_err(map_asset_error)?;
        Ok(())
    }
}
