use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use time::OffsetDateTime;
use tracing::warn;

use app_assets::{AppAssetError, AppAssetResult};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum PartitionStrategy {
    NoPartition,
    #[default]
    IngestDate,
    AutoDetect,
    UserDefined,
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
        let clickhouse_expr = if parquet_object_key.starts_with("s3://") {
            parquet_object_key.to_string()
        } else {
            table_identifier.clone()
        };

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
            clickhouse_table_expr: clickhouse_expr,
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
        let warehouse_id = self.resolve_warehouse_id().await?;
        let url = format!(
            "{}/v1/{}/namespaces",
            self.catalog_url.trim_end_matches('/'),
            warehouse_id
        );
        let resp = self
            .client
            .post(&url)
            .header("Content-Type", "application/json")
            .json(&serde_json::json!({
                "namespace": [namespace],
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
        warehouse_id: &str,
        namespace: &str,
        table_name: &str,
        schema_json: &Value,
    ) -> Result<String, AppAssetError> {
        let url = format!(
            "{}/v1/{}/namespaces/{}/tables",
            self.catalog_url.trim_end_matches('/'),
            warehouse_id,
            namespace
        );
        let fields = Self::to_iceberg_fields(schema_json);
        let resp = self
            .client
            .post(&url)
            .header("Content-Type", "application/json")
            .json(&serde_json::json!({
                "name": table_name,
                "schema": {
                    "type": "struct",
                    "schema-id": 0,
                    "identifier-field-ids": [],
                    "fields": fields
                },
                "partition-spec": {
                    "spec-id": 0,
                    "fields": []
                },
                "write-order": {
                    "order-id": 0,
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

    fn to_iceberg_fields(schema_json: &Value) -> Vec<serde_json::Value> {
        let from_embedded = schema_json
            .get("fields")
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default();
        let source_fields = if from_embedded.is_empty() {
            schema_json.as_array().cloned().unwrap_or_default()
        } else {
            from_embedded
        };
        if source_fields.is_empty() {
            return vec![serde_json::json!({
                "id": 1,
                "name": "value",
                "required": false,
                "type": "string"
            })];
        }

        source_fields
            .iter()
            .enumerate()
            .map(|(idx, field)| {
                let name = field
                    .get("canonical_name")
                    .or_else(|| field.get("name"))
                    .and_then(|v| v.as_str())
                    .filter(|v| !v.trim().is_empty())
                    .unwrap_or("value");
                let arrow_type = field
                    .get("arrow_type")
                    .or_else(|| field.get("type"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("Utf8");
                let nullable = field
                    .get("nullable")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(true);
                serde_json::json!({
                    "id": (idx + 1) as i32,
                    "name": name,
                    "required": !nullable,
                    "type": Self::arrow_to_iceberg_type(arrow_type)
                })
            })
            .collect()
    }

    fn arrow_to_iceberg_type(arrow_type: &str) -> &'static str {
        let lower = arrow_type.to_ascii_lowercase();
        if lower.contains("int64") {
            "long"
        } else if lower.contains("int32") {
            "int"
        } else if lower.contains("float64") {
            "double"
        } else if lower.contains("float32") {
            "float"
        } else if lower.contains("boolean") {
            "boolean"
        } else if lower.contains("timestamp") {
            "timestamp"
        } else {
            "string"
        }
    }

    async fn resolve_warehouse_id(&self) -> Result<String, AppAssetError> {
        if uuid::Uuid::parse_str(&self.warehouse_name).is_ok() {
            return Ok(self.warehouse_name.clone());
        }

        #[derive(Deserialize)]
        struct WarehousesResp {
            warehouses: Vec<WarehouseItem>,
        }
        #[derive(Deserialize)]
        struct WarehouseItem {
            id: String,
            name: String,
        }

        let manage_base = self
            .catalog_url
            .trim_end_matches('/')
            .trim_end_matches("/catalog");
        let url = format!("{manage_base}/management/v1/warehouse");
        let resp = self.client.get(&url).send().await.map_err(|e| {
            warn!(error = %e, "lakekeeper warehouse list request failed");
            AppAssetError::ServiceUnavailable(format!("iceberg warehouse resolve: {e}"))
        })?;
        let status = resp.status();
        if !status.is_success() {
            let body = resp.text().await.unwrap_or_default();
            warn!(status = %status, body = %body, "lakekeeper warehouse list failed");
            return Err(AppAssetError::ServiceUnavailable(format!(
                "iceberg warehouse resolve returned {status}: {body}"
            )));
        }
        let body: WarehousesResp = resp.json().await.map_err(|e| {
            AppAssetError::ServiceUnavailable(format!("iceberg warehouse resolve decode: {e}"))
        })?;
        let by_name = body
            .warehouses
            .iter()
            .find(|w| w.name == self.warehouse_name)
            .map(|w| w.id.clone());
        by_name
            .or_else(|| body.warehouses.first().map(|w| w.id.clone()))
            .ok_or(AppAssetError::ServiceUnavailable(
                "iceberg warehouse not found".to_string(),
            ))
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

        let warehouse_id = self.resolve_warehouse_id().await?;
        self.ensure_namespace(&namespace).await?;
        self.create_table_via_rest(&warehouse_id, &namespace, &table_name, _schema_json)
            .await?;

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
            clickhouse_table_expr: if parquet_object_key.starts_with("s3://") {
                parquet_object_key.to_string()
            } else {
                table_identifier
            },
            registered_at: OffsetDateTime::now_utc(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{IcebergRegistrar, NoopIcebergRegistrar, PartitionStrategy};

    #[test]
    fn partition_strategy_metadata_is_stable() {
        assert_eq!(PartitionStrategy::NoPartition.as_str(), "no_partition");
        assert_eq!(PartitionStrategy::IngestDate.as_str(), "ingest_date");
        assert_eq!(PartitionStrategy::AutoDetect.as_str(), "auto_detect");
        assert_eq!(PartitionStrategy::UserDefined.as_str(), "user_defined");
        assert_eq!(
            PartitionStrategy::NoPartition.partition_spec_fields().len(),
            0
        );
        assert_eq!(
            PartitionStrategy::IngestDate.partition_spec_fields().len(),
            1
        );
    }

    #[tokio::test]
    async fn noop_registrar_returns_consistent_identifier() {
        let registrar = NoopIcebergRegistrar {
            catalog_name: "catalog-dev".to_string(),
            warehouse_name: "warehouse-dev".to_string(),
            clickhouse_database: "default".to_string(),
        };
        let owner = uuid::Uuid::now_v7();
        let asset = uuid::Uuid::now_v7();
        let result = registrar
            .register_table(
                owner,
                asset,
                3,
                "orders",
                "lakehouse/orders.parquet",
                &serde_json::json!({}),
                PartitionStrategy::IngestDate,
            )
            .await
            .expect("noop register should succeed");

        assert_eq!(result.catalog_name, "catalog-dev");
        assert_eq!(result.warehouse_name, "warehouse-dev");
        assert_eq!(result.clickhouse_database, "default");
        assert!(result.namespace.contains(&owner.simple().to_string()));
        assert!(result.table_name.contains("orders"));
        assert_eq!(result.table_location, "lakehouse/orders.parquet");
    }
}
