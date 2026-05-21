use std::{collections::BTreeMap, net::IpAddr, str::FromStr, sync::Arc};

use app_assets::ObjectStorage;
use app_worker::{EventHandler, HandlerContext, HandlerError, HandlerResult};
use async_trait::async_trait;
use domain_events::EventEnvelope;
use infra_ingestion::{
    CanonicalColumn, CsvReader, DetectedFormat, ExcelReader, FormatReader, InMemoryParquetWriter,
    IngestionService, JsonReader, NdjsonReader, ParquetReader, StandardizedWriter, TableContext,
    YamlReader,
};
use infra_lakehouse::{IcebergRegistrar, PartitionStrategy, QueryEngine};
use infra_pii::{PiiDetector, PiiMode, PiiSignal};
use sha2::{Digest, Sha256};
use sqlx::Row;
use uuid::Uuid;

#[derive(Clone)]
pub struct DataAssetFileUploadedHandler {
    pool: sqlx::PgPool,
    nats_environment: String,
    storage: Arc<dyn ObjectStorage>,
    iceberg_registrar: Arc<dyn IcebergRegistrar>,
    query_engine: Arc<dyn QueryEngine>,
    pii_detector: Arc<dyn PiiDetector>,
    pii_enabled: bool,
    pii_mode: PiiMode,
    ingestion_service: IngestionService,
    parquet_writer: InMemoryParquetWriter,
    staging_bucket: String,
}

#[derive(Clone)]
pub struct PiiRuntime {
    pub detector: Arc<dyn PiiDetector>,
    pub enabled: bool,
    pub mode: PiiMode,
}

impl DataAssetFileUploadedHandler {
    pub fn new(
        pool: sqlx::PgPool,
        nats_environment: impl Into<String>,
        storage: Arc<dyn ObjectStorage>,
        iceberg_registrar: Arc<dyn IcebergRegistrar>,
        query_engine: Arc<dyn QueryEngine>,
        pii: PiiRuntime,
        staging_bucket: impl Into<String>,
    ) -> Self {
        Self {
            pool,
            nats_environment: nats_environment.into(),
            storage,
            iceberg_registrar,
            query_engine,
            pii_detector: pii.detector,
            pii_enabled: pii.enabled,
            pii_mode: pii.mode,
            ingestion_service: IngestionService,
            parquet_writer: InMemoryParquetWriter::new(),
            staging_bucket: staging_bucket.into(),
        }
    }

    fn build_reader(format: DetectedFormat) -> Result<Box<dyn FormatReader>, HandlerError> {
        match format {
            DetectedFormat::Csv => Ok(Box::new(CsvReader::default())),
            DetectedFormat::Json => Ok(Box::new(JsonReader)),
            DetectedFormat::Ndjson => Ok(Box::new(NdjsonReader)),
            DetectedFormat::Yaml => Ok(Box::new(YamlReader)),
            DetectedFormat::Excel => Ok(Box::new(ExcelReader::default())),
            DetectedFormat::Parquet => Ok(Box::new(ParquetReader)),
            DetectedFormat::Unknown => Err(HandlerError::Permanent(
                "unsupported file format".to_string(),
            )),
        }
    }

    fn detect_pii_signal_local(
        column_name: &str,
        canonical_name: &str,
        sample_values: &[String],
    ) -> serde_json::Value {
        let merged_name = format!("{column_name} {canonical_name}");
        let lower = merged_name.to_ascii_lowercase();
        let mut name_hits: Vec<&str> = [
            ("email", "email"),
            ("mail", "email"),
            ("phone", "phone"),
            ("mobile", "phone"),
            ("tel", "phone"),
            ("id_card", "id_card"),
            ("身份证", "id_card"),
            ("passport", "id_card"),
            ("bank", "bank_card"),
            ("银行卡", "bank_card"),
            ("address", "address"),
            ("地址", "address"),
            ("name", "name"),
            ("姓名", "name"),
            ("ip", "ip_address"),
            ("ip_address", "ip_address"),
        ]
        .iter()
        .filter(|(keyword, _)| lower.contains(keyword))
        .map(|(_, signal)| *signal)
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect::<Vec<_>>();

        let mut sample_hits = std::collections::BTreeSet::new();
        for sample in sample_values {
            let trimmed = sample.trim();
            if trimmed.is_empty() {
                continue;
            }
            if trimmed.contains('@')
                && trimmed
                    .split('@')
                    .nth(1)
                    .is_some_and(|domain| domain.contains('.'))
            {
                sample_hits.insert("email");
            }
            if IpAddr::from_str(trimmed).is_ok() {
                sample_hits.insert("ip_address");
            }
            let digits = trimmed
                .chars()
                .filter(char::is_ascii_digit)
                .collect::<String>();
            let digit_len = digits.len();
            if digit_len == 11 && digits.starts_with('1') {
                sample_hits.insert("phone");
            }
            if (digit_len == 15 || digit_len == 18)
                && trimmed
                    .chars()
                    .all(|ch| ch.is_ascii_digit() || ch.eq_ignore_ascii_case(&'x'))
            {
                sample_hits.insert("id_card");
            }
            if (13..=19).contains(&digit_len) {
                sample_hits.insert("bank_card");
            }
        }

        for hit in &sample_hits {
            if !name_hits.iter().any(|existing| existing == hit) {
                name_hits.push(hit);
            }
        }
        name_hits.sort_unstable();
        name_hits.dedup();

        let confidence = if !sample_hits.is_empty() {
            "high"
        } else if !name_hits.is_empty() {
            "medium"
        } else {
            "none"
        };

        serde_json::json!({
            "signals": name_hits,
            "confidence": confidence,
            "sample_count": sample_values.len(),
            "pattern_hits": sample_hits.into_iter().collect::<Vec<_>>(),
        })
    }

    fn collect_column_samples(preview_rows: &serde_json::Value) -> BTreeMap<String, Vec<String>> {
        let mut by_column: BTreeMap<String, Vec<String>> = BTreeMap::new();
        let rows = preview_rows
            .get("rows")
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default();

        for row in rows {
            let Some(obj) = row.as_object() else {
                continue;
            };
            for (column, value) in obj {
                let text = match value {
                    serde_json::Value::Null => continue,
                    serde_json::Value::String(v) => v.clone(),
                    serde_json::Value::Bool(v) => v.to_string(),
                    serde_json::Value::Number(v) => v.to_string(),
                    other => other.to_string(),
                };
                if text.trim().is_empty() {
                    continue;
                }
                let samples = by_column.entry(column.clone()).or_default();
                if samples.len() < 16 && !samples.iter().any(|existing| existing == &text) {
                    samples.push(text);
                }
            }
        }
        by_column
    }

    async fn detect_pii_signal(
        &self,
        column_name: &str,
        canonical_name: &str,
        sample_values: &[String],
    ) -> serde_json::Value {
        if !self.pii_enabled {
            return Self::detect_pii_signal_local(column_name, canonical_name, sample_values);
        }
        let out: Result<PiiSignal, _> = self
            .pii_detector
            .detect_column(column_name, canonical_name, sample_values)
            .await;
        match out {
            Ok(signal) => serde_json::to_value(signal).unwrap_or_else(|_| {
                Self::detect_pii_signal_local(column_name, canonical_name, sample_values)
            }),
            Err(_) => Self::detect_pii_signal_local(column_name, canonical_name, sample_values),
        }
    }

    async fn mask_preview_rows(&self, preview_rows: serde_json::Value) -> serde_json::Value {
        if self.pii_mode != PiiMode::MaskPreview || !self.pii_enabled {
            return preview_rows;
        }
        Self::mask_preview_rows_with_detector(preview_rows, self.pii_detector.as_ref()).await
    }

    async fn mask_preview_rows_with_detector(
        mut root: serde_json::Value,
        detector: &dyn PiiDetector,
    ) -> serde_json::Value {
        if let Some(rows) = root.get_mut("rows").and_then(|v| v.as_array_mut()) {
            for row in rows {
                let Some(obj) = row.as_object_mut() else {
                    continue;
                };
                for value in obj.values_mut() {
                    if let Some(text) = value.as_str()
                        && !text.trim().is_empty()
                        && let Ok(masked) = detector.mask_value(text).await
                    {
                        *value = serde_json::Value::String(masked);
                    }
                }
            }
        }
        root
    }

    fn staging_prefix(job_id: Uuid) -> String {
        format!("ingestion_job={}/", job_id.simple())
    }

    async fn record_orphan(
        pool: &sqlx::PgPool,
        job_id: Uuid,
        bucket: &str,
        object_key: &str,
        reason: &str,
    ) -> Result<(), HandlerError> {
        let orphan_entry = serde_json::json!({
            "bucket": bucket,
            "key": object_key,
            "reason": reason,
            "recorded_at": chrono::Utc::now().to_rfc3339(),
        });
        sqlx::query(
            r#"
            UPDATE data_ingestion_jobs
            SET output_summary = jsonb_set(
                COALESCE(output_summary, '{}'::jsonb),
                '{orphan_objects}',
                COALESCE(output_summary -> 'orphan_objects', '[]'::jsonb) || $1::jsonb
            ),
            updated_at = NOW()
            WHERE id = $2
            "#,
        )
        .bind(serde_json::json!([orphan_entry]))
        .bind(job_id)
        .execute(pool)
        .await
        .map_err(|e| HandlerError::Transient(e.to_string()))?;
        Ok(())
    }

    async fn schedule_staging_cleanup(
        tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
        job_id: Uuid,
        staging_prefix: &str,
    ) -> Result<(), HandlerError> {
        sqlx::query(
            r#"
            UPDATE data_ingestion_jobs
            SET output_summary = jsonb_set(
                COALESCE(output_summary, '{}'::jsonb),
                '{staging_cleanup}',
                $1::jsonb
            ),
            updated_at = NOW()
            WHERE id = $2
            "#,
        )
        .bind(serde_json::json!({
            "prefix": staging_prefix,
            "status": "pending_cleanup",
            "scheduled_at": chrono::Utc::now().to_rfc3339(),
        }))
        .bind(job_id)
        .execute(&mut **tx)
        .await
        .map_err(|e| HandlerError::Transient(e.to_string()))?;
        Ok(())
    }

    async fn upsert_columns(
        tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
        table_id: Uuid,
        columns: &[CanonicalColumn],
    ) -> Result<(), HandlerError> {
        for col in columns {
            sqlx::query(
                r#"
                INSERT INTO data_asset_table_columns (
                    id, table_id, ordinal, original_name, canonical_name,
                    arrow_type, nullable, sample_values, null_count, distinct_estimate,
                    min_value, max_value, quality_score, created_at
                ) VALUES (
                    $1, $2, $3, $4, $5,
                    $6, $7, '[]'::jsonb, NULL, NULL,
                    NULL, NULL, NULL, NOW()
                )
                ON CONFLICT (table_id, canonical_name)
                DO UPDATE SET
                    ordinal = EXCLUDED.ordinal,
                    original_name = EXCLUDED.original_name,
                    arrow_type = EXCLUDED.arrow_type,
                    nullable = EXCLUDED.nullable
                "#,
            )
            .bind(Uuid::now_v7())
            .bind(table_id)
            .bind(col.ordinal as i32)
            .bind(&col.original_name)
            .bind(&col.canonical_name)
            .bind(&col.arrow_type)
            .bind(col.nullable)
            .execute(&mut **tx)
            .await
            .map_err(|e| HandlerError::Transient(e.to_string()))?;
        }
        Ok(())
    }
}

#[async_trait]
impl EventHandler for DataAssetFileUploadedHandler {
    fn name(&self) -> &'static str {
        "data-asset-file-uploaded"
    }

    fn interested_subjects(&self) -> &'static [&'static str] {
        &[
            "hermes.*.file.uploaded.v1",
            "hermes.*.asset.file.uploaded.v1",
        ]
    }

    async fn handle(
        &self,
        _ctx: HandlerContext,
        event: EventEnvelope,
    ) -> Result<HandlerResult, HandlerError> {
        let file_id = event
            .payload
            .get("file_id")
            .and_then(|v| v.as_str())
            .and_then(|v| Uuid::parse_str(v).ok())
            .ok_or_else(|| HandlerError::InvalidPayload("missing file_id".to_string()))?;
        let asset_id = event
            .payload
            .get("asset_id")
            .and_then(|v| v.as_str())
            .and_then(|v| Uuid::parse_str(v).ok())
            .ok_or_else(|| HandlerError::InvalidPayload("missing asset_id".to_string()))?;
        let version_id = event
            .payload
            .get("version_id")
            .and_then(|v| v.as_str())
            .and_then(|v| Uuid::parse_str(v).ok())
            .ok_or_else(|| HandlerError::InvalidPayload("missing version_id".to_string()))?;
        let owner_user_id = event
            .payload
            .get("owner_user_id")
            .and_then(|v| v.as_str())
            .and_then(|v| Uuid::parse_str(v).ok())
            .ok_or_else(|| HandlerError::InvalidPayload("missing owner_user_id".to_string()))?;

        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(|e| HandlerError::Transient(e.to_string()))?;

        let recovery_pool = self.pool.clone();
        let recovery_file_id = file_id;

        let result: Result<HandlerResult, HandlerError> = async {
            let idempotency_key = format!("file-uploaded:{recovery_file_id}");
            let inserted_job_id: Option<Uuid> = sqlx::query_scalar(
                r#"
                INSERT INTO data_ingestion_jobs (
                    id, asset_id, version_id, source_file_id, job_type, status,
                    attempt_count, idempotency_key, input_format, parser_options,
                    schema_strategy, schema_json, output_summary, created_at, updated_at
                ) VALUES (
                    $1, $2, $3, $4, 'ingest_file', 'running',
                    1, $5, NULL, '{}'::jsonb,
                    'infer_sample_then_validate', '[]'::jsonb, '{}'::jsonb, NOW(), NOW()
                )
                ON CONFLICT (idempotency_key) DO NOTHING
                RETURNING id
                "#,
            )
            .bind(Uuid::now_v7())
            .bind(asset_id)
            .bind(version_id)
            .bind(file_id)
            .bind(&idempotency_key)
            .fetch_optional(&mut *tx)
            .await
            .map_err(|e| HandlerError::Transient(e.to_string()))?;

            if inserted_job_id.is_none() {
                tx.rollback()
                    .await
                    .map_err(|e| HandlerError::Transient(e.to_string()))?;
                return Ok(HandlerResult::Skipped("already processed".to_string()));
            }

            let job_id = inserted_job_id.expect("checked above");
            let staging_prefix = Self::staging_prefix(job_id);

            sqlx::query(
                r#"UPDATE data_ingestion_jobs
                   SET output_summary = jsonb_set(
                       COALESCE(output_summary, '{}'::jsonb), '{staging}', $1::jsonb
                   ), updated_at = NOW()
                   WHERE id = $2"#,
            )
            .bind(serde_json::json!({"prefix": staging_prefix, "bucket": self.staging_bucket}))
            .bind(job_id)
            .execute(&mut *tx)
            .await
            .map_err(|e| HandlerError::Transient(e.to_string()))?;

            let file_row = sqlx::query(
                r#"SELECT original_filename, safe_filename, declared_mime,
                          size_bytes, minio_bucket, minio_object_key
                   FROM data_asset_files WHERE id = $1 LIMIT 1"#,
            )
            .bind(file_id)
            .fetch_one(&mut *tx)
            .await
            .map_err(|e| HandlerError::Transient(e.to_string()))?;

            let original_filename: String = file_row
                .try_get("original_filename")
                .map_err(|e| HandlerError::Transient(e.to_string()))?;
            let safe_filename: String = file_row
                .try_get("safe_filename")
                .map_err(|e| HandlerError::Transient(e.to_string()))?;
            let declared_mime: Option<String> = file_row
                .try_get("declared_mime")
                .map_err(|e| HandlerError::Transient(e.to_string()))?;
            let size_bytes: Option<i64> = file_row
                .try_get("size_bytes")
                .map_err(|e| HandlerError::Transient(e.to_string()))?;
            let minio_bucket: String = file_row
                .try_get("minio_bucket")
                .map_err(|e| HandlerError::Transient(e.to_string()))?;
            let minio_object_key: String = file_row
                .try_get("minio_object_key")
                .map_err(|e| HandlerError::Transient(e.to_string()))?;

            let bytes = self
                .storage
                .get_object(&minio_bucket, &minio_object_key)
                .await
                .map_err(|e| HandlerError::Transient(e.to_string()))?;
            let detected = IngestionService::detect_format(
                Some(&original_filename),
                &bytes,
                declared_mime.as_deref(),
            );
            let reader = Self::build_reader(detected)?;
            let inferred = reader
                .infer_schema(&bytes, Some(&original_filename))
                .map_err(HandlerError::Permanent)?;
            let batches = reader
                .read_batches(&bytes, inferred.schema)
                .map_err(HandlerError::Permanent)?;
            let parquet_results = self
                .parquet_writer
                .write_parquet_batches(
                    &TableContext {
                        asset_id,
                        version_id,
                        table_name: safe_filename.clone(),
                    },
                    batches,
                )
                .await
                .map_err(HandlerError::Permanent)?;
            let parquet_result = parquet_results
                .first()
                .ok_or_else(|| HandlerError::Permanent("empty parquet output".to_string()))?;

            let parquet_object_key = format!(
                "{}table={}/file={}/{}.parquet",
                staging_prefix,
                safe_filename
                    .split('.')
                    .next()
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or("table"),
                file_id.simple(),
                Uuid::now_v7().simple()
            );
            self.storage
                .put_object(
                    &self.staging_bucket,
                    &parquet_object_key,
                    parquet_result.parquet_data.clone(),
                    Some("application/vnd.apache.parquet"),
                )
                .await
                .map_err(|e| HandlerError::Transient(e.to_string()))?;

            let ingestion = self
                .ingestion_service
                .ingest(Some(&original_filename), &bytes, declared_mime.as_deref())
                .map_err(|e| HandlerError::Permanent(e.to_string()))?;

            let detected_format = format!("{:?}", detected).to_ascii_lowercase();
            let table = ingestion
                .tables
                .first()
                .ok_or_else(|| HandlerError::Permanent("ingestion produced no table".to_string()))?;

            let logical_table_name = if table.table_name.trim().is_empty() {
                safe_filename
                    .split('.')
                    .next()
                    .filter(|x| !x.trim().is_empty())
                    .unwrap_or("table")
                    .to_string()
            } else {
                table.table_name.clone()
            };

            let table_id: Uuid = sqlx::query_scalar(
                r#"
                INSERT INTO data_asset_tables (
                    id, asset_id, version_id, source_file_id, table_name,
                    display_name, table_kind, row_count, column_count,
                    schema_json, schema_fingerprint, status, created_at, updated_at
                ) VALUES (
                    $1, $2, $3, $4, $5,
                    $6, 'logical', $7, $8,
                    $9, $10, 'ready', NOW(), NOW()
                )
                ON CONFLICT (version_id, table_name)
                DO UPDATE SET
                    source_file_id = EXCLUDED.source_file_id,
                    row_count = EXCLUDED.row_count,
                    column_count = EXCLUDED.column_count,
                    schema_json = EXCLUDED.schema_json,
                    schema_fingerprint = EXCLUDED.schema_fingerprint,
                    updated_at = NOW()
                RETURNING id
                "#,
            )
            .bind(Uuid::now_v7())
            .bind(asset_id)
            .bind(version_id)
            .bind(file_id)
            .bind(&logical_table_name)
            .bind(Some(logical_table_name.clone()))
            .bind(table.row_count)
            .bind(table.columns.len() as i64)
            .bind(&table.schema_json)
            .bind(&table.schema_fingerprint)
            .fetch_one(&mut *tx)
            .await
            .map_err(|e| HandlerError::Transient(e.to_string()))?;

            Self::upsert_columns(&mut tx, table_id, &table.columns).await?;

            let version_no: i32 = sqlx::query_scalar(
                "SELECT version_no FROM data_asset_versions WHERE id = $1",
            )
            .bind(version_id)
            .fetch_one(&mut *tx)
            .await
            .map_err(|e| HandlerError::Transient(e.to_string()))?;

            let iceberg_ref = self
                .iceberg_registrar
                .register_table(
                    owner_user_id,
                    asset_id,
                    version_no,
                    &logical_table_name,
                    &format!("s3://{}/{}", self.staging_bucket, parquet_object_key),
                    &table.schema_json,
                    PartitionStrategy::IngestDate,
                )
                .await
                .map_err(|e| HandlerError::Transient(e.to_string()))?;

            sqlx::query(
                r#"
                INSERT INTO iceberg_table_refs (
                    id, asset_id, version_id, table_id,
                    catalog_name, warehouse_name, namespace, table_name,
                    table_identifier, table_location, current_snapshot_id, schema_id,
                    partition_spec_id, clickhouse_database, clickhouse_table_expr,
                    status, created_at, updated_at
                ) VALUES (
                    $1, $2, $3, $4,
                    $5, $6, $7, $8,
                    $9, $10, $11, $12,
                    $13, $14, $15,
                    'registered', NOW(), NOW()
                )
                ON CONFLICT (version_id, table_id)
                DO UPDATE SET
                    table_identifier = EXCLUDED.table_identifier,
                    table_location = EXCLUDED.table_location,
                    current_snapshot_id = EXCLUDED.current_snapshot_id,
                    schema_id = EXCLUDED.schema_id,
                    partition_spec_id = EXCLUDED.partition_spec_id,
                    clickhouse_database = EXCLUDED.clickhouse_database,
                    clickhouse_table_expr = EXCLUDED.clickhouse_table_expr,
                    status = EXCLUDED.status,
                    updated_at = NOW()
                "#,
            )
            .bind(Uuid::now_v7())
            .bind(asset_id)
            .bind(version_id)
            .bind(table_id)
            .bind(&iceberg_ref.catalog_name)
            .bind(&iceberg_ref.warehouse_name)
            .bind(&iceberg_ref.namespace)
            .bind(&iceberg_ref.table_name)
            .bind(&iceberg_ref.table_identifier)
            .bind(&iceberg_ref.table_location)
            .bind(iceberg_ref.current_snapshot_id)
            .bind(iceberg_ref.schema_id)
            .bind(iceberg_ref.partition_spec_id)
            .bind(&iceberg_ref.clickhouse_database)
            .bind(&iceberg_ref.clickhouse_table_expr)
            .execute(&mut *tx)
            .await
            .map_err(|e| HandlerError::Transient(e.to_string()))?;

            let clickhouse_rows = self
                .query_engine
                .count_rows(
                    &iceberg_ref.clickhouse_database,
                    &iceberg_ref.clickhouse_table_expr,
                )
                .await
                .unwrap_or(parquet_result.row_count as i64);

            let table_profile = self
                .query_engine
                .profile_table(
                    &iceberg_ref.clickhouse_database,
                    &iceberg_ref.clickhouse_table_expr,
                )
                .await
                .unwrap_or_else(|_| {
                    serde_json::json!({
                        "table": logical_table_name,
                        "row_count": clickhouse_rows,
                        "column_count": table.columns.len(),
                    })
                });
            let column_profiles = self
                .query_engine
                .profile_columns(
                    &iceberg_ref.clickhouse_database,
                    &iceberg_ref.clickhouse_table_expr,
                )
                .await
                .unwrap_or_else(|_| serde_json::Value::Array(Vec::new()));
            let preview_rows = self
                .query_engine
                .preview_rows(
                    &iceberg_ref.clickhouse_database,
                    &iceberg_ref.clickhouse_table_expr,
                    50,
                )
                .await
                .unwrap_or_default();
            let preview_rows = self.mask_preview_rows(preview_rows).await;
            let column_samples = Self::collect_column_samples(&preview_rows);
            let mut pii_per_column: BTreeMap<String, serde_json::Value> = BTreeMap::new();
            let mut high_risk_columns = 0usize;
            let quality_profile_id = Uuid::now_v7();

            for col in &table.columns {
                let sample_values = column_samples
                    .get(&col.canonical_name)
                    .cloned()
                    .unwrap_or_default();
                let pii_signal = self
                    .detect_pii_signal(&col.original_name, &col.canonical_name, &sample_values)
                    .await;
                let is_high_risk = pii_signal
                    .get("high_risk")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                if is_high_risk {
                    high_risk_columns += 1;
                }
                pii_per_column.insert(col.canonical_name.clone(), pii_signal.clone());
            }

            let profile_json = serde_json::json!({
                "ingestion_profile": ingestion.profile.profile_json,
                "query_engine_profile": table_profile,
                "query_engine_column_profiles": column_profiles,
                "pii_summary": {
                    "mode": format!("{:?}", self.pii_mode).to_ascii_lowercase(),
                    "enabled": self.pii_enabled,
                    "high_risk_columns": high_risk_columns,
                    "has_high_risk": high_risk_columns > 0,
                    "columns": pii_per_column
                }
            });

            let persisted_profile_id: Uuid = sqlx::query_scalar(
                r#"
                INSERT INTO data_quality_profiles (
                    id, asset_id, version_id, table_id,
                    row_count, column_count, file_count,
                    parquet_size_bytes, raw_size_bytes,
                    completeness_score, uniqueness_score, validity_score,
                    consistency_score, overall_score,
                    profiling_engine, profile_json, generated_at, created_at
                ) VALUES (
                    $1, $2, $3, $4,
                    $5, $6, 1,
                    $7, $8,
                    $9, $10, $11, $12, $13,
                    $14, $15, NOW(), NOW()
                )
                ON CONFLICT (version_id, table_id)
                DO UPDATE SET
                    row_count = EXCLUDED.row_count,
                    column_count = EXCLUDED.column_count,
                    parquet_size_bytes = EXCLUDED.parquet_size_bytes,
                    raw_size_bytes = EXCLUDED.raw_size_bytes,
                    completeness_score = EXCLUDED.completeness_score,
                    uniqueness_score = EXCLUDED.uniqueness_score,
                    validity_score = EXCLUDED.validity_score,
                    consistency_score = EXCLUDED.consistency_score,
                    overall_score = EXCLUDED.overall_score,
                    profiling_engine = EXCLUDED.profiling_engine,
                    profile_json = EXCLUDED.profile_json,
                    generated_at = NOW()
                RETURNING id
                "#,
            )
            .bind(quality_profile_id)
            .bind(asset_id)
            .bind(version_id)
            .bind(table_id)
            .bind(clickhouse_rows)
            .bind(ingestion.profile.column_count)
            .bind(parquet_result.parquet_bytes as i64)
            .bind(size_bytes)
            .bind(ingestion.profile.completeness_score)
            .bind(ingestion.profile.uniqueness_score)
            .bind(ingestion.profile.validity_score)
            .bind(ingestion.profile.consistency_score)
            .bind(ingestion.profile.overall_score)
            .bind("clickhouse+ingestion")
            .bind(&profile_json)
            .fetch_one(&mut *tx)
            .await
            .map_err(|e| HandlerError::Transient(e.to_string()))?;

            for col in &table.columns {
                let pii_signal = pii_per_column
                    .get(&col.canonical_name)
                    .cloned()
                    .unwrap_or_else(|| serde_json::json!({}));
                sqlx::query(
                    r#"
                    INSERT INTO data_quality_column_profiles (
                        id, profile_id, table_id, column_name, arrow_type,
                        null_count, null_ratio, distinct_estimate, duplicate_ratio,
                        min_value, max_value, avg_value, stddev_value,
                        top_values, pattern_summary, pii_signal, created_at
                    ) VALUES (
                        $1, $2, $3, $4, $5,
                        NULL, NULL, NULL, NULL,
                        NULL, NULL, NULL, NULL,
                        '[]'::jsonb, '{}'::jsonb, $6::jsonb, NOW()
                    )
                    ON CONFLICT (table_id, column_name)
                    DO UPDATE SET
                        profile_id = EXCLUDED.profile_id,
                        arrow_type = EXCLUDED.arrow_type,
                        pii_signal = EXCLUDED.pii_signal
                    "#,
                )
                .bind(Uuid::now_v7())
                .bind(persisted_profile_id)
                .bind(table_id)
                .bind(&col.canonical_name)
                .bind(&col.arrow_type)
                .bind(pii_signal)
                .execute(&mut *tx)
                .await
                .map_err(|e| HandlerError::Transient(e.to_string()))?;
            }

            sqlx::query(
                "UPDATE data_asset_files SET ingestion_status='profiled', detected_format=$2, completed_at=COALESCE(completed_at, NOW()) WHERE id=$1",
            )
            .bind(file_id)
            .bind(&detected_format)
            .execute(&mut *tx)
            .await
            .map_err(|e| HandlerError::Transient(e.to_string()))?;

            let content_fingerprint = format!("{:x}", Sha256::digest(&parquet_result.parquet_data));
            sqlx::query(
                "UPDATE data_asset_versions
                 SET status='profile_ready',
                     row_count=$2,
                     table_count=(SELECT COUNT(*)::int FROM data_asset_tables WHERE version_id=$1),
                     schema_fingerprint=COALESCE(schema_fingerprint,$3),
                     content_fingerprint=COALESCE(content_fingerprint,$4),
                     updated_at=NOW()
                 WHERE id=$1",
            )
            .bind(version_id)
            .bind(clickhouse_rows)
            .bind(&table.schema_fingerprint)
            .bind(content_fingerprint)
            .execute(&mut *tx)
            .await
            .map_err(|e| HandlerError::Transient(e.to_string()))?;

            sqlx::query("UPDATE data_assets SET status='profile_ready', updated_at=NOW() WHERE id=$1")
                .bind(asset_id)
                .execute(&mut *tx)
                .await
                .map_err(|e| HandlerError::Transient(e.to_string()))?;

            let output_summary = serde_json::json!({
                "detected_format": detected_format,
                "table_name": logical_table_name,
                "row_count": clickhouse_rows,
                "column_count": table.columns.len(),
                "raw_size_bytes": size_bytes.unwrap_or_default(),
                "raw_bucket": minio_bucket,
                "raw_object_key": minio_object_key,
                "parquet_bucket": self.staging_bucket,
                "parquet_object_key": parquet_object_key,
                "parquet_bytes": parquet_result.parquet_bytes,
                "iceberg_table": iceberg_ref.table_identifier,
                "query_engine_profile": table_profile,
                "query_engine_column_profiles": column_profiles,
                "query_preview_rows": preview_rows,
            });

            sqlx::query(
                r#"
                UPDATE data_ingestion_jobs
                SET status='succeeded', finished_at=NOW(),
                    input_format=$2,
                    output_summary=$3, updated_at=NOW()
                WHERE id=$1
                "#,
            )
            .bind(job_id)
            .bind(&detected_format)
            .bind(&output_summary)
            .execute(&mut *tx)
            .await
            .map_err(|e| HandlerError::Transient(e.to_string()))?;

            Self::schedule_staging_cleanup(&mut tx, job_id, &staging_prefix).await?;

            let subject = format!(
                "hermes.{}.quality.report.generated.v1",
                self.nats_environment
            );
            sqlx::query(
                r#"
                INSERT INTO outbox_events (
                    id, event_type, event_version, subject, aggregate_type, aggregate_id, actor_user_id,
                    payload, metadata, status, max_attempts, next_attempt_at, occurred_at, created_at, updated_at
                ) VALUES (
                    $1, 'quality.report.generated.v1', 1, $2, 'data_asset', $3, $4,
                    $5, '{}'::jsonb, 'pending', 10, NOW(), NOW(), NOW(), NOW()
                )
                "#,
            )
            .bind(Uuid::now_v7())
            .bind(subject)
            .bind(asset_id)
            .bind(owner_user_id)
            .bind(
                serde_json::to_value(domain_assets::DataAssetProfileGeneratedV1 {
                    asset_id,
                    version_id,
                    table_id,
                    file_id,
                    bucket: self.staging_bucket.clone(),
                    object_key: parquet_object_key.clone(),
                    detected_format: detected_format.clone(),
                })
                .unwrap_or_default(),
            )
            .execute(&mut *tx)
            .await
            .map_err(|e| HandlerError::Transient(e.to_string()))?;

            tx.commit()
                .await
                .map_err(|e| HandlerError::Transient(e.to_string()))?;

            Ok(HandlerResult::Succeeded(serde_json::json!({
                "file_id": file_id,
                "asset_id": asset_id,
                "version_id": version_id,
                "table_id": table_id,
                "row_count": clickhouse_rows,
                "detected_format": detected_format,
            })))
        }
        .await;

        match result {
            Ok(ok) => Ok(ok),
            Err(err) => {
                let idempotency_key = format!("file-uploaded:{recovery_file_id}");
                let err_string = format!("{err:?}");
                let _ = sqlx::query(
                    "UPDATE data_ingestion_jobs SET status='failed', error_code='INGESTION_FAILED', error_message=$1, finished_at=NOW(), updated_at=NOW() WHERE idempotency_key=$2",
                )
                .bind(&err_string)
                .bind(&idempotency_key)
                .execute(&recovery_pool)
                .await;

                let failure_subject =
                    format!("hermes.{}.asset.ingestion.failed.v1", self.nats_environment);
                let _ = sqlx::query(
                    r#"
                    INSERT INTO outbox_events (
                        id, event_type, event_version, subject, aggregate_type, aggregate_id, actor_user_id,
                        payload, metadata, status, max_attempts, next_attempt_at, occurred_at, created_at, updated_at
                    ) VALUES (
                        $1, 'DataAssetIngestionFailed', 1, $2, 'data_asset_file', $3, $4,
                        $5, '{}'::jsonb, 'pending', 10, NOW(), NOW(), NOW(), NOW()
                    )
                    "#,
                )
                .bind(Uuid::now_v7())
                .bind(failure_subject)
                .bind(asset_id)
                .bind(owner_user_id)
                .bind(
                    serde_json::to_value(domain_assets::DataAssetIngestionFailedV1 {
                        asset_id,
                        version_id,
                        file_id,
                        error_code: "INGESTION_FAILED".to_string(),
                        error_message: err_string,
                    })
                    .unwrap_or_default(),
                )
                .execute(&recovery_pool)
                .await;

                if let Ok(Some(job_id)) = sqlx::query_scalar::<_, Uuid>(
                    "SELECT id FROM data_ingestion_jobs WHERE idempotency_key = $1",
                )
                .bind(&idempotency_key)
                .fetch_optional(&recovery_pool)
                .await
                {
                    let staging_prefix = Self::staging_prefix(job_id);
                    let _ = Self::record_orphan(
                        &recovery_pool,
                        job_id,
                        &self.staging_bucket,
                        &staging_prefix,
                        "ingestion_failed",
                    )
                    .await;
                }
                Err(err)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use async_trait::async_trait;
    use infra_ingestion::DetectedFormat;
    use infra_pii::{PiiDetector, PiiError, PiiSignal};

    use super::DataAssetFileUploadedHandler;

    struct MaskOnlyDetector;

    #[async_trait]
    impl PiiDetector for MaskOnlyDetector {
        async fn detect_column(
            &self,
            _column_name: &str,
            _canonical_name: &str,
            _sample_values: &[String],
        ) -> Result<PiiSignal, PiiError> {
            Ok(PiiSignal {
                signals: vec![],
                confidence: "none".to_string(),
                sample_count: 0,
                pattern_hits: vec![],
                high_risk: false,
                hit_count: 0,
            })
        }

        async fn mask_value(&self, value: &str) -> Result<String, PiiError> {
            Ok(format!("MASKED({value})"))
        }
    }

    #[test]
    fn detect_pii_uses_name_and_sample_patterns() {
        let from_name = DataAssetFileUploadedHandler::detect_pii_signal_local(
            "customer_email",
            "customer_email",
            &[],
        );
        assert_eq!(from_name["confidence"], "medium");
        assert!(
            from_name["signals"]
                .as_array()
                .expect("signals should be array")
                .iter()
                .any(|v| v.as_str() == Some("email"))
        );

        let from_samples = DataAssetFileUploadedHandler::detect_pii_signal_local(
            "raw_value",
            "raw_value",
            &[
                "alice@example.com".to_string(),
                "13800138000".to_string(),
                "127.0.0.1".to_string(),
            ],
        );
        assert_eq!(from_samples["confidence"], "high");
        let signals = from_samples["signals"]
            .as_array()
            .expect("signals should be array");
        assert!(signals.iter().any(|v| v.as_str() == Some("email")));
        assert!(signals.iter().any(|v| v.as_str() == Some("phone")));
        assert!(signals.iter().any(|v| v.as_str() == Some("ip_address")));
    }

    #[test]
    fn collect_column_samples_deduplicates_and_caps_entries() {
        let preview = serde_json::json!({
            "rows": [
                {"email": "a@example.com", "age": 10},
                {"email": "a@example.com", "age": 11},
                {"email": "b@example.com", "age": 12}
            ]
        });

        let samples = DataAssetFileUploadedHandler::collect_column_samples(&preview);
        let email = samples.get("email").expect("email samples");
        assert_eq!(email.len(), 2);
        assert!(email.iter().any(|v| v == "a@example.com"));
        assert!(email.iter().any(|v| v == "b@example.com"));
        let age = samples.get("age").expect("age samples");
        assert_eq!(age.len(), 3);
    }

    #[tokio::test]
    async fn mask_preview_rows_with_detector_masks_string_values() {
        let input = serde_json::json!({
            "rows": [
                {"email":"alice@example.com", "age":"18"},
                {"email":"bob@example.com"}
            ]
        });
        let out = DataAssetFileUploadedHandler::mask_preview_rows_with_detector(
            input,
            Arc::new(MaskOnlyDetector).as_ref(),
        )
        .await;
        let rows = out["rows"].as_array().expect("rows array");
        assert_eq!(rows[0]["email"], "MASKED(alice@example.com)");
        assert_eq!(rows[1]["email"], "MASKED(bob@example.com)");
    }

    #[test]
    fn build_reader_supports_all_known_formats() {
        let known = [
            DetectedFormat::Csv,
            DetectedFormat::Json,
            DetectedFormat::Ndjson,
            DetectedFormat::Yaml,
            DetectedFormat::Excel,
            DetectedFormat::Parquet,
        ];
        for format in known {
            let reader = DataAssetFileUploadedHandler::build_reader(format);
            assert!(reader.is_ok(), "reader should exist for {format:?}");
        }

        let unknown = DataAssetFileUploadedHandler::build_reader(DetectedFormat::Unknown);
        assert!(unknown.is_err(), "unknown format must be rejected");
    }

    #[test]
    fn reader_builder_supports_all_known_formats() {
        let formats = [
            DetectedFormat::Csv,
            DetectedFormat::Json,
            DetectedFormat::Ndjson,
            DetectedFormat::Yaml,
            DetectedFormat::Excel,
            DetectedFormat::Parquet,
        ];
        for format in formats {
            let reader = DataAssetFileUploadedHandler::build_reader(format);
            assert!(reader.is_ok(), "format {format:?} should be supported");
        }
        assert!(DataAssetFileUploadedHandler::build_reader(DetectedFormat::Unknown).is_err());
    }
}
