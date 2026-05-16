use async_trait::async_trait;
use clickhouse::Client;
use serde::Deserialize;
use serde_json::Value;
use tracing::warn;

use app_assets::{AppAssetError, AppAssetResult};

#[async_trait]
pub trait QueryEngine: Send + Sync {
    async fn table_exists(&self, database: &str, table_expr: &str) -> AppAssetResult<bool>;
    async fn count_rows(&self, database: &str, table_expr: &str) -> AppAssetResult<i64>;
    async fn describe_table(&self, database: &str, table_expr: &str) -> AppAssetResult<Value>;
    async fn profile_table(&self, database: &str, table_expr: &str) -> AppAssetResult<Value>;
    async fn profile_columns(&self, database: &str, table_expr: &str) -> AppAssetResult<Value>;
    async fn preview_rows(
        &self,
        database: &str,
        table_expr: &str,
        limit: u64,
    ) -> AppAssetResult<Value>;
}

#[derive(Clone)]
pub struct ClickHouseQueryEngine {
    client: Client,
    allow_experimental: bool,
    s3_endpoint: String,
    s3_access_key: String,
    s3_secret_key: String,
}

impl ClickHouseQueryEngine {
    pub fn new(
        base_url: &str,
        database: &str,
        user: &str,
        password: &str,
        s3_endpoint: &str,
        s3_access_key: &str,
        s3_secret_key: &str,
    ) -> Self {
        let client = Client::default()
            .with_url(base_url)
            .with_database(database)
            .with_user(user)
            .with_password(password);
        Self {
            client,
            allow_experimental: false,
            s3_endpoint: s3_endpoint.to_string(),
            s3_access_key: s3_access_key.to_string(),
            s3_secret_key: s3_secret_key.to_string(),
        }
    }

    pub fn with_experimental(mut self) -> Self {
        self.allow_experimental = true;
        self
    }

    async fn scalar_i64(&self, sql: &str) -> AppAssetResult<i64> {
        #[derive(Debug, Deserialize, clickhouse::Row)]
        struct ScalarRow {
            count: i64,
        }

        let mut cursor = self
            .client
            .query(sql)
            .fetch::<ScalarRow>()
            .map_err(|e| AppAssetError::ServiceUnavailable(e.to_string()))?;
        if let Some(row) = cursor
            .next()
            .await
            .map_err(|e| AppAssetError::ServiceUnavailable(e.to_string()))?
        {
            Ok(row.count)
        } else {
            Ok(0)
        }
    }

    fn as_query_target(&self, table_expr: &str) -> AppAssetResult<String> {
        if !table_expr.starts_with("s3://") {
            return Ok(table_expr.to_string());
        }
        let without_scheme = table_expr.trim_start_matches("s3://");
        let (bucket, key) = without_scheme.split_once('/').ok_or_else(|| {
            AppAssetError::InvalidInput(format!("invalid s3 uri expression: {table_expr}"))
        })?;
        let endpoint = self.s3_endpoint.trim_end_matches('/');
        let url = format!("{endpoint}/{bucket}/{key}");
        let safe_url = url.replace('\'', "''");
        let safe_key = self.s3_access_key.replace('\'', "''");
        let safe_secret = self.s3_secret_key.replace('\'', "''");
        Ok(format!(
            "s3('{safe_url}', '{safe_key}', '{safe_secret}', 'Parquet')"
        ))
    }
}

#[async_trait]
impl QueryEngine for ClickHouseQueryEngine {
    async fn table_exists(&self, database: &str, table_expr: &str) -> AppAssetResult<bool> {
        if table_expr.starts_with("s3://") {
            let target = self.as_query_target(table_expr)?;
            let sql = format!("SELECT count() AS count FROM {target} LIMIT 1");
            return self.scalar_i64(&sql).await.map(|_| true);
        }
        if self.allow_experimental {
            let _ = self
                .client
                .query("SET allow_experimental_database_iceberg = 1")
                .execute()
                .await;
        }
        let sql = format!(
            "SELECT count() AS count FROM system.tables WHERE database = '{}' AND name = '{}'",
            database,
            table_expr.replace('`', "")
        );
        Ok(self.scalar_i64(&sql).await? > 0)
    }

    async fn count_rows(&self, _database: &str, table_expr: &str) -> AppAssetResult<i64> {
        if self.allow_experimental {
            let _ = self
                .client
                .query("SET allow_experimental_database_iceberg = 1")
                .execute()
                .await;
        }
        let target = self.as_query_target(table_expr)?;
        let sql = format!("SELECT count() AS count FROM {target}");
        self.scalar_i64(&sql).await
    }

    async fn describe_table(&self, _database: &str, table_expr: &str) -> AppAssetResult<Value> {
        #[derive(Debug, Deserialize, clickhouse::Row)]
        struct ColRow {
            name: String,
            #[serde(rename = "type")]
            col_type: String,
        }

        let target = self.as_query_target(table_expr)?;
        let sql = format!("DESCRIBE TABLE {target}");
        let mut cursor = self.client.query(&sql).fetch::<ColRow>().map_err(|e| {
            warn!(error = %e, table_expr, "clickhouse describe failed");
            AppAssetError::ServiceUnavailable(format!("describe table: {e}"))
        })?;

        let mut columns = Vec::new();
        while let Some(row) = cursor
            .next()
            .await
            .map_err(|e| AppAssetError::ServiceUnavailable(e.to_string()))?
        {
            columns.push(serde_json::json!({
                "name": row.name,
                "type": row.col_type,
            }));
        }

        Ok(serde_json::json!({
                    "table": table_expr,
            "columns": columns,
        }))
    }

    async fn profile_table(&self, _database: &str, table_expr: &str) -> AppAssetResult<Value> {
        let row_count = self.count_rows("", table_expr).await.unwrap_or(0);
        // Count columns via describe
        let describe = self
            .describe_table("", table_expr)
            .await
            .unwrap_or_default();
        let column_count = describe["columns"].as_array().map(|a| a.len()).unwrap_or(0);

        Ok(serde_json::json!({
            "table": table_expr,
            "row_count": row_count,
            "column_count": column_count,
        }))
    }

    async fn profile_columns(&self, _database: &str, table_expr: &str) -> AppAssetResult<Value> {
        let describe = self
            .describe_table("", table_expr)
            .await
            .unwrap_or_default();
        let cols = describe["columns"].as_array().cloned().unwrap_or_default();

        let mut profiles = Vec::new();
        for col in &cols {
            let col_name = col["name"].as_str().unwrap_or("?");
            let mut profile = serde_json::json!({
                "column_name": col_name,
                "arrow_type": col["type"],
                "null_count": null,
                "null_ratio": null,
                "distinct_estimate": null,
                "min_value": null,
                "max_value": null,
                "top_values": [],
            });

            // Try per-column stats; soft-fail on any column that breaks.
            if let Ok(Some(stats)) = self.column_stats(table_expr, col_name).await {
                let null_ratio = if stats.total > 0 {
                    stats.null_count as f64 / stats.total as f64
                } else {
                    0.0
                };
                profile["null_count"] = serde_json::json!(stats.null_count);
                profile["null_ratio"] = serde_json::json!(null_ratio);
                profile["distinct_estimate"] = serde_json::json!(stats.uniq);
                profile["min_value"] = serde_json::json!(stats.min_value);
                profile["max_value"] = serde_json::json!(stats.max_value);
            }

            profiles.push(profile);
        }

        Ok(serde_json::Value::Array(profiles))
    }

    async fn preview_rows(
        &self,
        _database: &str,
        table_expr: &str,
        limit: u64,
    ) -> AppAssetResult<Value> {
        if self.allow_experimental {
            let _ = self
                .client
                .query("SET allow_experimental_database_iceberg = 1")
                .execute()
                .await;
        }
        let effective_limit = limit.clamp(1, 50);
        let describe = self.describe_table("", table_expr).await?;
        let columns = describe["columns"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .filter_map(|c| {
                c.get("name")
                    .and_then(|n| n.as_str())
                    .map(ToString::to_string)
            })
            .collect::<Vec<_>>();

        let rows = if columns.is_empty() {
            Vec::new()
        } else {
            #[derive(Debug, Deserialize, clickhouse::Row)]
            struct PreviewRow {
                row_json: String,
            }

            let kv_pairs = columns
                .iter()
                .map(|col| {
                    let safe_key = col.replace('\'', "''");
                    let safe_col = col.replace('`', "``");
                    format!("'{safe_key}', toJSONString(`{safe_col}`)")
                })
                .collect::<Vec<_>>()
                .join(", ");

            let target = self.as_query_target(table_expr)?;
            let sql = format!(
                "SELECT toJSONString(map({kv_pairs})) AS row_json FROM {target} LIMIT {effective_limit}"
            );
            let mut cursor = self
                .client
                .query(&sql)
                .fetch::<PreviewRow>()
                .map_err(|e| AppAssetError::ServiceUnavailable(e.to_string()))?;
            let mut parsed = Vec::new();
            while let Some(row) = cursor
                .next()
                .await
                .map_err(|e| AppAssetError::ServiceUnavailable(e.to_string()))?
            {
                let mut obj = serde_json::from_str::<serde_json::Map<String, Value>>(&row.row_json)
                    .unwrap_or_default();
                for val in obj.values_mut() {
                    if let Some(s) = val.as_str()
                        && let Ok(parsed_value) = serde_json::from_str::<Value>(s)
                    {
                        *val = parsed_value;
                    }
                }
                parsed.push(Value::Object(obj));
            }
            parsed
        };
        let count = self.count_rows("", table_expr).await.unwrap_or(0);
        Ok(serde_json::json!({
            "table": table_expr,
            "limit": effective_limit,
            "total_rows": count,
            "rows": rows,
            "note": "preview is capped and intended for metadata review only"
        }))
    }
}

// ── Helpers ─────────────────────────────────────────────────────────

#[derive(Debug, Deserialize, clickhouse::Row)]
struct ColumnStatsRow {
    null_count: i64,
    total: i64,
    uniq: i64,
    min_value: Option<String>,
    max_value: Option<String>,
}

impl ClickHouseQueryEngine {
    async fn column_stats(
        &self,
        table_expr: &str,
        col_name: &str,
    ) -> Result<Option<ColumnStatsRow>, AppAssetError> {
        let sql = format!(
            "SELECT \
               countIf(isNull(`{col}`)) AS null_count, \
               count() AS total, \
               uniqCombined64(`{col}`) AS uniq, \
               toString(min(`{col}`)) AS min_value, \
               toString(max(`{col}`)) AS max_value \
             FROM {table}",
            col = col_name,
            table = self.as_query_target(table_expr)?,
        );

        let mut cursor = self
            .client
            .query(&sql)
            .fetch::<ColumnStatsRow>()
            .map_err(|e| AppAssetError::ServiceUnavailable(e.to_string()))?;

        cursor
            .next()
            .await
            .map_err(|e| AppAssetError::ServiceUnavailable(e.to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::ClickHouseQueryEngine;

    #[test]
    fn as_query_target_converts_s3_uri_to_clickhouse_s3_function() {
        let engine = ClickHouseQueryEngine::new(
            "http://localhost:8123",
            "default",
            "default",
            "",
            "http://minio:9000",
            "ak",
            "sk",
        );

        let target = engine
            .as_query_target("s3://bucket/path/to/data.parquet")
            .expect("s3 target");
        assert!(target.starts_with("s3('http://minio:9000/bucket/path/to/data.parquet'"));
        assert!(target.contains("'Parquet'"));
    }

    #[test]
    fn as_query_target_rejects_invalid_s3_expression() {
        let engine = ClickHouseQueryEngine::new(
            "http://localhost:8123",
            "default",
            "default",
            "",
            "http://minio:9000",
            "ak",
            "sk",
        );

        let err = engine
            .as_query_target("s3://bucket-only")
            .expect_err("invalid s3 uri should fail");
        let msg = format!("{err:?}");
        assert!(msg.contains("invalid s3 uri expression"));
    }
}
