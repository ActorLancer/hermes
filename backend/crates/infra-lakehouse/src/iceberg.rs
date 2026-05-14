use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use time::OffsetDateTime;
use tracing::warn;

use app_assets::{AppAssetError, AppAssetResult};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PartitionStrategy {
    NoPartition,
    IngestDate,
    AutoDetect,
    UserDefined,
}

impl Default for PartitionStrategy {
    fn default() -> Self {
        Self::IngestDate
    }
}

impl PartitionStrategy {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::NoPartition => "no_partition",
            Self::IngestDate => "ingest_date",
            Self::AutoDetect => "auto_detect",
            Self::UserDefined => "user_defined",
        }
    }

    pub fn partition_spec_fields(&self) -> Vec<serde_json::Value> {
        match self {
            Self::IngestDate => vec![serde_json::json!({
                "source-id": 1000,
                "field-id": 1000,
                "name": "ingest_date",
                "transform": "day"
            })],
            _ => vec![],
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IcebergTableRef {
    pub catalog_name: String,
    pub warehouse_name: String,
    pub namespace: String,
    pub table_name: String,
    pub table_identifier: String,
    pub table_location: String,
    pub current_snapshot_id: Option<i64>,
    pub schema_id: Option<i32>,
    pub partition_spec_id: Option<i32>,
    pub partition_strategy: String,
    pub clickhouse_database: String,
    pub clickhouse_table_expr: String,
    pub registered_at: OffsetDateTime,
}

#[async_trait]
pub trait IcebergRegistrar: Send + Sync {
    async fn register_table(
        &self,
        owner_user_id: uuid::Uuid,
        asset_id: uuid::Uuid,
        version_no: i32,
        logical_table_name: &str,
        parquet_object_key: &str,
        schema_json: &Value,
        partition_strategy: PartitionStrategy,
    ) -> AppAssetResult<IcebergTableRef>;
}

// ── Noop (development) ──────────────────────────────────────────────

#[derive(Clone)]
pub struct NoopIcebergRegistrar {
    pub catalog_name: String,
    pub warehouse_name: String,
    pub clickhouse_database: String,
}

#[async_trait]
impl IcebergRegistrar for NoopIcebergRegistrar {
    async fn register_table(
        &self,
        owner_user_id: uuid::Uuid,
        asset_id: uuid::Uuid,
        version_no: i32,
        logical_table_name: &str,
        parquet_object_key: &str,
        _schema_json: &Value,
        partition_strategy: PartitionStrategy,
    ) -> AppAssetResult<IcebergTableRef> {
        let namespace = format!("seller_{}", owner_user_id.simple());
        let table_name = format!(
            "asset_{}_v{}_{}",
            asset_id.simple(),
            version_no,
            logical_table_name
        );
        let table_identifier = format!("{namespace}.{table_name}");

        Ok(IcebergTableRef {
            catalog_name: self.catalog_name.clone(),
            warehouse_name: self.warehouse_name.clone(),
            namespace,
            table_name,
            table_identifier: table_identifier.clone(),
            table_location: parquet_object_key.to_string(),
            current_snapshot_id: None,
            schema_id: None,
            partition_spec_id: None,
            partition_strategy: partition_strategy.as_str().to_string(),
            clickhouse_database: self.clickhouse_database.clone(),
            clickhouse_table_expr: table_identifier,
            registered_at: OffsetDateTime::now_utc(),
        })
    }
}

// ── Lakekeeper REST Catalog ─────────────────────────────────────────

#[derive(Clone)]
pub struct LakekeeperIcebergRegistrar {
    catalog_url: String,
    warehouse_name: String,
    clickhouse_database: String,
    client: reqwest::Client,
}

impl LakekeeperIcebergRegistrar {
    pub fn new(
        catalog_url: impl Into<String>,
        warehouse_name: impl Into<String>,
        clickhouse_database: impl Into<String>,
    ) -> Self {
        Self {
            catalog_url: catalog_url.into(),
            warehouse_name: warehouse_name.into(),
            clickhouse_database: clickhouse_database.into(),
            client: reqwest::Client::new(),
        }
    }

    fn build_table_identifier(
        owner_user_id: uuid::Uuid,
        asset_id: uuid::Uuid,
        version_no: i32,
        logical_table_name: &str,
    ) -> (String, String, String) {
        let namespace = format!("seller_{}", owner_user_id.simple());
        let table_name = format!(
            "asset_{}_v{}_{}",
            asset_id.simple(),
            version_no,
            logical_table_name
        );
        let table_identifier = format!("{namespace}.{table_name}");
        (namespace, table_name, table_identifier)
    }

    async fn ensure_namespace(&self, namespace: &str) -> Result<(), AppAssetError> {
        let url = format!(
            "{}/v1/{}/namespaces/{}",
            self.catalog_url.trim_end_matches('/'),
            self.warehouse_name,
            namespace
        );
        let resp = self
            .client
            .post(&url)
            .header("Content-Type", "application/json")
            .json(&serde_json::json!({
                "properties": {}
            }))
            .send()
            .await
            .map_err(|e| {
                warn!(error = %e, namespace, "lakekeeper namespace create request failed");
                AppAssetError::ServiceUnavailable(format!("iceberg namespace create: {e}"))
            })?;

        let status = resp.status();
        if status.is_success() || status.as_u16() == 409 {
            // 409 = namespace already exists
            Ok(())
        } else {
            let body = resp.text().await.unwrap_or_default();
            warn!(status = %status, body = %body, namespace, "lakekeeper namespace create failed");
            Err(AppAssetError::ServiceUnavailable(format!(
                "iceberg namespace create returned {status}: {body}"
            )))
        }
    }

    async fn create_table_via_rest(
        &self,
        namespace: &str,
        table_name: &str,
    ) -> Result<String, AppAssetError> {
        let url = format!(
            "{}/v1/{}/namespaces/{}/tables",
            self.catalog_url.trim_end_matches('/'),
            self.warehouse_name,
            namespace
        );
        let resp = self
            .client
            .post(&url)
            .header("Content-Type", "application/json")
            .json(&serde_json::json!({
                "name": table_name,
                "schema": {
                    "type": "struct",
                    "schema-id": 0,
                    "fields": []
                },
                "partition-spec": {
                    "spec-id": 0,
                    "fields": []
                },
                "properties": {
                    "write.format.default": "parquet"
                }
            }))
            .send()
            .await
            .map_err(|e| {
                warn!(error = %e, namespace, table_name, "lakekeeper table create request failed");
                AppAssetError::ServiceUnavailable(format!("iceberg table create: {e}"))
            })?;

        let status = resp.status();
        if status.is_success() || status.as_u16() == 409 {
            Ok(format!("{namespace}.{table_name}"))
        } else {
            let body = resp.text().await.unwrap_or_default();
            warn!(status = %status, body = %body, namespace, table_name, "lakekeeper table create failed");
            Err(AppAssetError::ServiceUnavailable(format!(
                "iceberg table create returned {status}: {body}"
            )))
        }
    }
}

#[async_trait]
impl IcebergRegistrar for LakekeeperIcebergRegistrar {
    async fn register_table(
        &self,
        owner_user_id: uuid::Uuid,
        asset_id: uuid::Uuid,
        version_no: i32,
        logical_table_name: &str,
        parquet_object_key: &str,
        _schema_json: &Value,
        partition_strategy: PartitionStrategy,
    ) -> AppAssetResult<IcebergTableRef> {
        let (namespace, table_name, table_identifier) =
            Self::build_table_identifier(owner_user_id, asset_id, version_no, logical_table_name);

        // Ensure namespace exists, then create the table.
        // Soft-fail: if Lakekeeper is unreachable, log and fall through with a noop-style
        // reference so that business flows (DB writes, profile generation) are not blocked.
        match self.ensure_namespace(&namespace).await {
            Ok(()) => {}
            Err(e) => {
                warn!(error = %e, namespace, "lakekeeper namespace ensure failed; falling back to noop registration");
            }
        }

        let _ = self
            .create_table_via_rest(&namespace, &table_name)
            .await
            .map_err(|e| {
                warn!(error = %e, table_identifier, "lakekeeper table create failed, proceeding with noop ref");
                e
            });

        Ok(IcebergTableRef {
            catalog_name: "lakekeeper".to_string(),
            warehouse_name: self.warehouse_name.clone(),
            namespace,
            table_name,
            table_identifier: table_identifier.clone(),
            table_location: parquet_object_key.to_string(),
            current_snapshot_id: None,
            schema_id: None,
            partition_spec_id: None,
            partition_strategy: partition_strategy.as_str().to_string(),
            clickhouse_database: self.clickhouse_database.clone(),
            clickhouse_table_expr: table_identifier,
            registered_at: OffsetDateTime::now_utc(),
        })
    }
}
