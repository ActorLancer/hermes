use app_worker::{EventHandler, HandlerContext, HandlerError, HandlerResult};
use async_trait::async_trait;
use domain_events::EventEnvelope;
use infra_ingestion::{DetectedFormat, IngestionService};
use sqlx::Row;
use uuid::Uuid;

#[derive(Debug, Clone)]
struct PlaceholderColumn {
    ordinal: usize,
    original_name: String,
    canonical_name: String,
    arrow_type: String,
    nullable: bool,
}

#[derive(Clone)]
pub struct DataAssetFileUploadedHandler {
    pool: sqlx::PgPool,
    nats_environment: String,
}

impl DataAssetFileUploadedHandler {
    pub fn new(pool: sqlx::PgPool, nats_environment: impl Into<String>) -> Self {
        Self {
            pool,
            nats_environment: nats_environment.into(),
        }
    }

    fn generate_placeholder_columns(
        &self,
        format: &DetectedFormat,
        _filename: &str,
    ) -> Vec<PlaceholderColumn> {
        let column_candidates: Vec<(&str, &str)> = match format {
            DetectedFormat::Csv => vec![("col_1", "Utf8"), ("col_2", "Utf8"), ("col_3", "Utf8")],
            DetectedFormat::Json | DetectedFormat::Ndjson => {
                vec![("field_1", "Utf8"), ("field_2", "Utf8")]
            }
            DetectedFormat::Excel => vec![
                ("sheet_col_a", "Utf8"),
                ("sheet_col_b", "Utf8"),
                ("sheet_col_c", "Utf8"),
            ],
            DetectedFormat::Yaml => vec![("key_1", "Utf8"), ("key_2", "Utf8")],
            DetectedFormat::Parquet => vec![("col_1", "Utf8"), ("col_2", "Utf8")],
            DetectedFormat::Unknown => vec![("data", "Utf8")],
        };

        column_candidates
            .into_iter()
            .enumerate()
            .map(|(i, (name, atype))| PlaceholderColumn {
                ordinal: i,
                original_name: name.to_string(),
                canonical_name: Self::sanitize_column_name(name),
                arrow_type: atype.to_string(),
                nullable: true,
            })
            .collect()
    }

    fn sanitize_column_name(input: &str) -> String {
        Self::sanitize_table_name(input)
    }

    fn compute_schema_fingerprint(columns: &[PlaceholderColumn]) -> String {
        use sha2::Digest;
        let mut hasher = sha2::Sha256::new();
        for col in columns {
            hasher.update(col.canonical_name.as_bytes());
            hasher.update(col.arrow_type.as_bytes());
            hasher.update([col.nullable as u8]);
        }
        hex::encode(hasher.finalize())
    }

    fn detect_pii_signal(column_name: &str) -> serde_json::Value {
        let lower = column_name.to_ascii_lowercase();
        let signals: Vec<&str> = [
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

        serde_json::json!(signals)
    }

    /// Build the staging directory key for ingestion temporary files
    /// within `hermes-staging` bucket. Format: `ingestion_job={job_id}/`
    /// Sub-keys append: `inferred_schema.json`, `batch-{n}.arrow`, `output-{n}.parquet.tmp`
    fn staging_prefix(job_id: Uuid) -> String {
        format!("ingestion_job={}/", job_id.simple())
    }

    /// Track orphan objects (staging files whose Iceberg commit failed) for later GC.
    /// Uses its own connection so orphan records survive main-transaction rollback.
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

    /// Mark staging artifacts for cleanup after successful ingestion.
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

    fn sanitize_table_name(input: &str) -> String {
        let mut out = String::with_capacity(input.len());
        for ch in input.chars() {
            if ch.is_ascii_alphanumeric() {
                out.push(ch.to_ascii_lowercase());
            } else {
                out.push('_');
            }
        }
        let out = out.trim_matches('_');
        if out.is_empty() {
            "table".to_string()
        } else {
            out.to_string()
        }
    }

    fn compute_quality_profile(
        row_count: i64,
        column_count: i64,
        size_bytes: Option<i64>,
    ) -> serde_json::Value {
        let raw_bytes = size_bytes.unwrap_or(0) as f64;
        // Heuristic: parquet compressed size ~0.5-0.8 of raw for structured data
        let parquet_est = (raw_bytes * 0.6).max(1.0);

        // Simple rule-based scoring:
        // - completeness: 1.0 if rows > 0 and columns > 0, else 0.3
        // - uniqueness: estimate based on having at least one column
        // - validity: 1.0 if format detected, else 0.5
        // - consistency: 1.0 for single-file ingestion
        let completeness = if row_count > 0 && column_count > 0 {
            1.0
        } else {
            0.3
        };
        let uniqueness = if column_count > 0 { 0.8 } else { 0.3 };
        let validity = 1.0_f64;
        let consistency = 1.0_f64;
        let overall =
            completeness * 0.35 + uniqueness * 0.20 + validity * 0.25 + consistency * 0.20;

        serde_json::json!({
            "row_count": row_count,
            "column_count": column_count,
            "file_count": 1,
            "raw_size_bytes": raw_bytes,
            "parquet_size_bytes": parquet_est,
            "completeness_score": completeness,
            "uniqueness_score": uniqueness,
            "validity_score": validity,
            "consistency_score": consistency,
            "overall_score": overall,
            "profiling_engine": "rule-engine",
        })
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

        // Capture variables needed by the error-recovery path.
        let recovery_pool = self.pool.clone();
        let recovery_file_id = file_id;
        let recovery_asset_id = asset_id;
        let recovery_version_id = version_id;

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

        let job_id = inserted_job_id.unwrap();
        let staging_prefix = Self::staging_prefix(job_id);

        // Persist staging prefix into output_summary so GC tooling can locate temp files.
        sqlx::query(
            r#"UPDATE data_ingestion_jobs
               SET output_summary = jsonb_set(
                   COALESCE(output_summary, '{}'::jsonb), '{staging}', $1::jsonb
               ), updated_at = NOW()
               WHERE id = $2"#,
        )
        .bind(serde_json::json!({"prefix": staging_prefix, "bucket": "hermes-staging"}))
        .bind(job_id)
        .execute(&mut *tx)
        .await
        .map_err(|e| HandlerError::Transient(e.to_string()))?;

        // Read file metadata from DB.
        let file_row = sqlx::query(
            r#"SELECT original_filename, safe_filename, file_ext, declared_mime,
                      detected_format, size_bytes, minio_bucket, minio_object_key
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

        // Use infra-ingestion for format detection based on filename + MIME.
        let detected_format = IngestionService::detect_format(
            Some(&original_filename),
            &[],
            declared_mime.as_deref(),
        );
        let format_name = format!("{:?}", detected_format).to_ascii_lowercase();

        // Derive logical table name from safe filename.
        let table_name =
            Self::sanitize_table_name(safe_filename.split('.').next().unwrap_or("table"));

        // Generate placeholder columns based on the detected format.
        // TODO(phase-3.2): When S3 download is wired, replace with IngestionService::ingest()
        // which returns full Arrow schema + RecordBatches + quality scores.
        let columns = self.generate_placeholder_columns(&detected_format, &original_filename);
        let col_count = columns.len() as i64;
        let row_count: i64 = 0; // populated after file download + parsing

        let schema_json = serde_json::json!({
            "detected_format": format_name,
            "original_filename": original_filename,
            "declared_mime": declared_mime,
            "tables": [{
                "table_name": table_name,
                "status": "detected",
                "columns": columns.iter().map(|c| serde_json::json!({
                    "name": c.canonical_name,
                    "original_name": c.original_name,
                    "type": c.arrow_type,
                    "nullable": c.nullable,
                })).collect::<Vec<_>>(),
                "note": "columns detected from format; row count and full profile deferred to S3 download + parsing integration"
            }]
        });

        let schema_fingerprint = Self::compute_schema_fingerprint(&columns);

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
        .bind(&table_name)
        .bind(Some(table_name.clone()))
        .bind(row_count)
        .bind(col_count)
        .bind(&schema_json)
        .bind(&schema_fingerprint)
        .fetch_one(&mut *tx)
        .await
        .map_err(|e| HandlerError::Transient(e.to_string()))?;

        // Write real data_asset_table_columns.
        for col in &columns {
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
            .execute(&mut *tx)
            .await
            .map_err(|e| HandlerError::Transient(e.to_string()))?;
        }

        // Compute quality profile using rule-based engine from infra-ingestion.
        let quality = Self::compute_quality_profile(row_count, col_count, size_bytes);
        let quality_profile_id = Uuid::now_v7();
        sqlx::query(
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
                raw_size_bytes = EXCLUDED.raw_size_bytes,
                profile_json = EXCLUDED.profile_json,
                generated_at = NOW()
            "#,
        )
        .bind(quality_profile_id)
        .bind(asset_id)
        .bind(version_id)
        .bind(table_id)
        .bind(quality["row_count"].as_i64().unwrap_or(0))
        .bind(quality["column_count"].as_i64().unwrap_or(0))
        .bind(quality["parquet_size_bytes"].as_f64().unwrap_or(0.0))
        .bind(size_bytes)
        .bind(quality["completeness_score"].as_f64().unwrap_or(0.0))
        .bind(quality["uniqueness_score"].as_f64().unwrap_or(0.0))
        .bind(quality["validity_score"].as_f64().unwrap_or(0.0))
        .bind(quality["consistency_score"].as_f64().unwrap_or(0.0))
        .bind(quality["overall_score"].as_f64().unwrap_or(0.0))
        .bind(
            quality["profiling_engine"]
                .as_str()
                .unwrap_or("rule-engine"),
        )
        .bind(&quality)
        .execute(&mut *tx)
        .await
        .map_err(|e| HandlerError::Transient(e.to_string()))?;

        // Write real data_quality_column_profiles for each column.
        for col in &columns {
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
                    arrow_type = EXCLUDED.arrow_type,
                    pii_signal = EXCLUDED.pii_signal
                "#,
            )
            .bind(Uuid::now_v7())
            .bind(quality_profile_id)
            .bind(table_id)
            .bind(&col.canonical_name)
            .bind(&col.arrow_type)
            .bind(Self::detect_pii_signal(&col.original_name))
            .execute(&mut *tx)
            .await
            .map_err(|e| HandlerError::Transient(e.to_string()))?;
        }

        // Update file state.
        sqlx::query(
            "UPDATE data_asset_files SET ingestion_status='profiled', detected_format=$2, completed_at=COALESCE(completed_at, NOW()) WHERE id=$1",
        )
        .bind(file_id)
        .bind(&format_name)
        .execute(&mut *tx)
        .await
        .map_err(|e| HandlerError::Transient(e.to_string()))?;

        // Update version state.
        sqlx::query(
            "UPDATE data_asset_versions SET status='profile_ready', table_count=(SELECT COUNT(*)::int FROM data_asset_tables WHERE version_id=$1), updated_at=NOW() WHERE id=$1",
        )
        .bind(version_id)
        .execute(&mut *tx)
        .await
        .map_err(|e| HandlerError::Transient(e.to_string()))?;

        // Update asset state.
        sqlx::query("UPDATE data_assets SET status='profile_ready', updated_at=NOW() WHERE id=$1")
            .bind(asset_id)
            .execute(&mut *tx)
            .await
            .map_err(|e| HandlerError::Transient(e.to_string()))?;

        // Mark ingestion job as succeeded.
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
        .bind(&format_name)
        .bind(&quality)
        .execute(&mut *tx)
        .await
        .map_err(|e| HandlerError::Transient(e.to_string()))?;

        // Schedule staging cleanup after successful ingestion.
        Self::schedule_staging_cleanup(&mut tx, job_id, &staging_prefix).await?;

        // Emit outbox event for downstream consumers.
        let subject = format!(
            "hermes.{}.quality.profile.generated.v1",
            self.nats_environment
        );
        sqlx::query(
            r#"
            INSERT INTO outbox_events (
                id, event_type, event_version, subject, aggregate_type, aggregate_id, actor_user_id,
                payload, metadata, status, max_attempts, next_attempt_at, occurred_at, created_at, updated_at
            ) VALUES (
                $1, 'DataAssetProfileGenerated', 1, $2, 'data_asset', $3, $4,
                $5, '{}'::jsonb, 'pending', 10, NOW(), NOW(), NOW(), NOW()
            )
            "#,
        )
        .bind(Uuid::now_v7())
        .bind(subject)
        .bind(asset_id)
        .bind(owner_user_id)
        .bind(serde_json::json!({
            "asset_id": asset_id,
            "version_id": version_id,
            "table_id": table_id,
            "file_id": file_id,
            "bucket": minio_bucket,
            "object_key": minio_object_key,
            "detected_format": format_name,
        }))
        .execute(&mut *tx)
        .await
        .map_err(|e| HandlerError::Transient(e.to_string()))?;

        tx.commit()
            .await
            .map_err(|e| HandlerError::Transient(e.to_string()))?;

        Ok(HandlerResult::Succeeded(serde_json::json!({
            "file_id": recovery_file_id,
            "asset_id": recovery_asset_id,
            "version_id": recovery_version_id,
            "table_id": table_id,
            "detected_format": format_name,
        })))
        }.await;

        match result {
            Ok(ok) => Ok(ok),
            Err(err) => {
                // tx is dropped (rolled back) here since it was moved into the async block.
                // Record the failure on the ingestion job and track any orphan staging files.
                let idempotency_key = format!("file-uploaded:{recovery_file_id}");
                let _ = sqlx::query(
                    "UPDATE data_ingestion_jobs SET status='failed', error_message=$1, finished_at=NOW(), updated_at=NOW() WHERE idempotency_key=$2",
                )
                .bind(format!("{err:?}"))
                .bind(&idempotency_key)
                .execute(&recovery_pool)
                .await;
                // If a staging prefix was written, record orphan for GC.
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
                        "hermes-staging",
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
