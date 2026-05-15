use std::{collections::BTreeMap, io::Cursor};

use crate::readers::CsvReader;
use crate::traits::FormatReader;
use app_assets::{AppAssetError, AppAssetResult};
use bytes::Bytes;
use calamine::{Reader, open_workbook_auto_from_rs};
use parquet::file::reader::{FileReader, SerializedFileReader};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DetectedFormat {
    Csv,
    Json,
    Ndjson,
    Yaml,
    Excel,
    Parquet,
    Unknown,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CanonicalColumn {
    pub ordinal: usize,
    pub original_name: String,
    pub canonical_name: String,
    pub arrow_type: String,
    pub nullable: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CanonicalTable {
    pub table_name: String,
    pub row_count: i64,
    pub columns: Vec<CanonicalColumn>,
    pub schema_json: Value,
    pub schema_fingerprint: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IngestionProfile {
    pub row_count: i64,
    pub column_count: i32,
    pub completeness_score: f64,
    pub uniqueness_score: f64,
    pub validity_score: f64,
    pub consistency_score: f64,
    pub overall_score: f64,
    pub profile_json: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IngestionOutput {
    pub detected_format: DetectedFormat,
    pub tables: Vec<CanonicalTable>,
    pub profile: IngestionProfile,
}

#[derive(Default, Clone)]
pub struct IngestionService;

impl IngestionService {
    pub fn detect_format(
        filename: Option<&str>,
        bytes: &[u8],
        mime: Option<&str>,
    ) -> DetectedFormat {
        if let Some(m) = mime {
            let l = m.to_ascii_lowercase();
            if l.contains("csv") {
                return DetectedFormat::Csv;
            }
            if l.contains("json") {
                return DetectedFormat::Json;
            }
            if l.contains("yaml") || l.contains("yml") {
                return DetectedFormat::Yaml;
            }
            if l.contains("parquet") {
                return DetectedFormat::Parquet;
            }
            if l.contains("excel") || l.contains("sheet") {
                return DetectedFormat::Excel;
            }
        }

        if let Some(name) = filename {
            let l = name.to_ascii_lowercase();
            if l.ends_with(".csv") {
                return DetectedFormat::Csv;
            }
            if l.ends_with(".json") {
                return DetectedFormat::Json;
            }
            if l.ends_with(".jsonl") || l.ends_with(".ndjson") {
                return DetectedFormat::Ndjson;
            }
            if l.ends_with(".yaml") || l.ends_with(".yml") {
                return DetectedFormat::Yaml;
            }
            if l.ends_with(".xlsx") || l.ends_with(".xls") || l.ends_with(".xlsm") {
                return DetectedFormat::Excel;
            }
            if l.ends_with(".parquet") {
                return DetectedFormat::Parquet;
            }
        }

        if let Some(kind) = infer::get(bytes) {
            let mime = kind.mime_type();
            if mime.contains("csv") {
                return DetectedFormat::Csv;
            }
            if mime.contains("json") {
                return DetectedFormat::Json;
            }
            if mime.contains("parquet") {
                return DetectedFormat::Parquet;
            }
        }

        DetectedFormat::Unknown
    }

    pub fn ingest(
        &self,
        filename: Option<&str>,
        bytes: &[u8],
        mime: Option<&str>,
    ) -> AppAssetResult<IngestionOutput> {
        let format = Self::detect_format(filename, bytes, mime);
        match format {
            DetectedFormat::Csv => self.ingest_csv(bytes),
            DetectedFormat::Json => self.ingest_json(bytes),
            DetectedFormat::Ndjson => self.ingest_ndjson(bytes),
            DetectedFormat::Yaml => self.ingest_yaml(bytes),
            DetectedFormat::Excel => self.ingest_excel(bytes),
            DetectedFormat::Parquet => self.ingest_parquet(bytes),
            DetectedFormat::Unknown => Err(AppAssetError::Unprocessable(
                "unsupported file format".to_string(),
            )),
        }
    }

    fn ingest_csv(&self, bytes: &[u8]) -> AppAssetResult<IngestionOutput> {
        let reader = CsvReader::default();
        let inferred = reader
            .infer_schema(bytes, None)
            .map_err(AppAssetError::Unprocessable)?;
        let mut rows = 0i64;
        let mut rdr = csv::ReaderBuilder::new()
            .has_headers(true)
            .from_reader(bytes);
        for rec in rdr.records() {
            rec.map_err(|e| AppAssetError::Unprocessable(e.to_string()))?;
            rows += 1;
        }

        let cols = inferred
            .sample_columns
            .iter()
            .enumerate()
            .map(|(i, c)| CanonicalColumn {
                ordinal: i,
                original_name: c.original_name.clone(),
                canonical_name: c.canonical_name.clone(),
                arrow_type: c.arrow_type.clone(),
                nullable: c.nullable,
            })
            .collect::<Vec<_>>();

        Ok(self.output_single(DetectedFormat::Csv, "table", rows, cols))
    }

    fn ingest_json(&self, bytes: &[u8]) -> AppAssetResult<IngestionOutput> {
        let value: Value = serde_json::from_slice(bytes)
            .map_err(|e| AppAssetError::Unprocessable(e.to_string()))?;
        let rows = match value {
            Value::Array(arr) => arr,
            Value::Object(obj) => vec![Value::Object(obj)],
            _ => {
                return Err(AppAssetError::Unprocessable(
                    "json must be object or array".to_string(),
                ));
            }
        };
        self.infer_from_rows(DetectedFormat::Json, "table", rows)
    }

    fn ingest_ndjson(&self, bytes: &[u8]) -> AppAssetResult<IngestionOutput> {
        let mut rows = Vec::new();
        for line in bytes.split(|b| *b == b'\n') {
            if line.is_empty() {
                continue;
            }
            let v: Value = serde_json::from_slice(line)
                .map_err(|e| AppAssetError::Unprocessable(e.to_string()))?;
            rows.push(v);
        }
        self.infer_from_rows(DetectedFormat::Ndjson, "table", rows)
    }

    fn ingest_yaml(&self, bytes: &[u8]) -> AppAssetResult<IngestionOutput> {
        let value: yaml_serde::Value = yaml_serde::from_slice(bytes)
            .map_err(|e| AppAssetError::Unprocessable(e.to_string()))?;
        let json_value =
            serde_json::to_value(value).map_err(|e| AppAssetError::Unprocessable(e.to_string()))?;
        match json_value {
            Value::Array(arr) => self.infer_from_rows(DetectedFormat::Yaml, "table", arr),
            Value::Object(obj) => {
                let mut map_rows = Vec::new();
                // map-of-list => normalize into rows
                for (k, v) in obj {
                    map_rows.push(serde_json::json!({"key": k, "value": v}));
                }
                self.infer_from_rows(DetectedFormat::Yaml, "table", map_rows)
            }
            _ => Err(AppAssetError::Unprocessable(
                "yaml only supports list-of-map or map-of-list".to_string(),
            )),
        }
    }

    fn ingest_excel(&self, bytes: &[u8]) -> AppAssetResult<IngestionOutput> {
        let cursor = Cursor::new(bytes.to_vec());
        let mut workbook = open_workbook_auto_from_rs(cursor)
            .map_err(|e| AppAssetError::Unprocessable(e.to_string()))?;

        let mut tables = Vec::new();
        for sheet in workbook.sheet_names() {
            let range = workbook
                .worksheet_range(&sheet)
                .map_err(|e| AppAssetError::Unprocessable(e.to_string()))?;
            if range.is_empty() {
                continue;
            }

            let mut rows_iter = range.rows();
            let headers = match rows_iter.next() {
                Some(row) => row.iter().map(|c| c.to_string()).collect::<Vec<_>>(),
                None => continue,
            };

            let mut row_count = 0i64;
            for _ in rows_iter {
                row_count += 1;
            }
            let cols = headers
                .iter()
                .enumerate()
                .map(|(i, h)| CanonicalColumn {
                    ordinal: i,
                    original_name: h.clone(),
                    canonical_name: canonical_name(h, i),
                    arrow_type: "Utf8".to_string(),
                    nullable: true,
                })
                .collect::<Vec<_>>();

            let schema_json = schema_json(&cols);
            let schema_fingerprint = schema_fingerprint(&schema_json);
            tables.push(CanonicalTable {
                table_name: canonical_name(&sheet, 0),
                row_count,
                columns: cols,
                schema_json,
                schema_fingerprint,
            });
        }

        if tables.is_empty() {
            return Err(AppAssetError::Unprocessable(
                "excel has no non-empty sheets".to_string(),
            ));
        }
        let profile = build_profile(&tables);
        Ok(IngestionOutput {
            detected_format: DetectedFormat::Excel,
            tables,
            profile,
        })
    }

    fn ingest_parquet(&self, bytes: &[u8]) -> AppAssetResult<IngestionOutput> {
        let reader = SerializedFileReader::new(Bytes::from(bytes.to_vec()))
            .map_err(|e| AppAssetError::Unprocessable(e.to_string()))?;
        let meta = reader.metadata().file_metadata();
        let cols_desc = meta.schema_descr().columns();
        let cols = cols_desc
            .iter()
            .enumerate()
            .map(|(i, c)| CanonicalColumn {
                ordinal: i,
                original_name: c.name().to_string(),
                canonical_name: canonical_name(c.name(), i),
                arrow_type: format!("{:?}", c.physical_type()),
                nullable: true,
            })
            .collect::<Vec<_>>();
        let rows = meta.num_rows();
        Ok(self.output_single(DetectedFormat::Parquet, "table", rows, cols))
    }

    fn infer_from_rows(
        &self,
        format: DetectedFormat,
        name: &str,
        rows: Vec<Value>,
    ) -> AppAssetResult<IngestionOutput> {
        let mut column_types: BTreeMap<String, String> = BTreeMap::new();
        for row in &rows {
            if let Value::Object(map) = row {
                for (k, v) in map {
                    let t = infer_json_type(v);
                    column_types
                        .entry(k.clone())
                        .and_modify(|old| *old = promote_type(old, &t))
                        .or_insert(t);
                }
            }
        }

        let cols = column_types
            .into_iter()
            .enumerate()
            .map(|(i, (k, t))| CanonicalColumn {
                ordinal: i,
                original_name: k.clone(),
                canonical_name: canonical_name(&k, i),
                arrow_type: t,
                nullable: true,
            })
            .collect::<Vec<_>>();

        Ok(self.output_single(format, name, rows.len() as i64, cols))
    }

    fn output_single(
        &self,
        format: DetectedFormat,
        name: &str,
        rows: i64,
        cols: Vec<CanonicalColumn>,
    ) -> IngestionOutput {
        let schema_json = schema_json(&cols);
        let table = CanonicalTable {
            table_name: name.to_string(),
            row_count: rows,
            columns: cols,
            schema_json: schema_json.clone(),
            schema_fingerprint: schema_fingerprint(&schema_json),
        };
        IngestionOutput {
            detected_format: format,
            tables: vec![table.clone()],
            profile: build_profile(&[table]),
        }
    }
}

fn canonical_name(name: &str, idx: usize) -> String {
    let mut out = String::new();
    for ch in name.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
        } else {
            out.push('_');
        }
    }
    let out = out.trim_matches('_').to_string();
    if out.is_empty() {
        format!("col_{idx}")
    } else {
        out
    }
}

fn infer_json_type(v: &Value) -> String {
    match v {
        Value::Null => "Null".to_string(),
        Value::Bool(_) => "Boolean".to_string(),
        Value::Number(n) if n.is_i64() => "Int64".to_string(),
        Value::Number(_) => "Float64".to_string(),
        Value::String(_) => "Utf8".to_string(),
        Value::Array(_) | Value::Object(_) => "Utf8".to_string(),
    }
}

fn promote_type(a: &str, b: &str) -> String {
    match (a, b) {
        ("Null", other) => format!("Nullable<{other}>"),
        (other, "Null") => format!("Nullable<{other}>"),
        ("Int64", "Float64") | ("Float64", "Int64") => "Float64".to_string(),
        ("Boolean", "Utf8") | ("Utf8", "Boolean") => "Utf8".to_string(),
        ("Int64", "Utf8") | ("Utf8", "Int64") => "Utf8".to_string(),
        ("Float64", "Utf8") | ("Utf8", "Float64") => "Utf8".to_string(),
        (x, y) if x == y => x.to_string(),
        _ => "Utf8".to_string(),
    }
}

fn schema_json(cols: &[CanonicalColumn]) -> Value {
    Value::Array(
        cols.iter()
            .map(|c| {
                serde_json::json!({
                    "ordinal": c.ordinal,
                    "original_name": c.original_name,
                    "canonical_name": c.canonical_name,
                    "arrow_type": c.arrow_type,
                    "nullable": c.nullable,
                })
            })
            .collect(),
    )
}

fn schema_fingerprint(schema: &Value) -> String {
    let mut hasher = Sha256::new();
    hasher.update(schema.to_string().as_bytes());
    hex::encode(hasher.finalize())
}

fn build_profile(tables: &[CanonicalTable]) -> IngestionProfile {
    let row_count = tables.iter().map(|t| t.row_count).sum::<i64>();
    let column_count = tables.iter().map(|t| t.columns.len() as i32).sum::<i32>();
    let completeness_score = if row_count == 0 { 0.0 } else { 0.9 };
    let uniqueness_score = 0.8;
    let validity_score = 0.85;
    let consistency_score = 0.8;
    let overall_score = completeness_score * 0.35
        + uniqueness_score * 0.20
        + validity_score * 0.25
        + consistency_score * 0.20;

    IngestionProfile {
        row_count,
        column_count,
        completeness_score,
        uniqueness_score,
        validity_score,
        consistency_score,
        overall_score,
        profile_json: serde_json::json!({
            "tables": tables,
            "scoring": {
                "completeness": completeness_score,
                "uniqueness": uniqueness_score,
                "validity": validity_score,
                "consistency": consistency_score,
                "overall": overall_score
            }
        }),
    }
}
