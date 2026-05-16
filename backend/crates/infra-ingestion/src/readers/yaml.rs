use std::sync::Arc;

use arrow::array::{
    Array, BooleanBuilder, Float64Builder, Int64Builder, StringBuilder, TimestampMillisecondBuilder,
};
use arrow::record_batch::RecordBatch;
use arrow_schema::{Field, Schema, SchemaRef};
use futures::StreamExt;

use crate::{
    DetectedFormat,
    traits::{
        ColumnInfo, FormatReader, RecordBatchStream, ScalarKind, SchemaInference,
        infer_scalar_kind, kind_matches, promote_kind, scalar_kind_to_arrow,
    },
};

pub struct YamlReader;

fn canonical_schema(
    keys: &[String],
    kinds: &[ScalarKind],
    nullable: &[bool],
) -> (SchemaRef, Vec<ColumnInfo>) {
    let mut fields = Vec::with_capacity(keys.len());
    let mut columns = Vec::with_capacity(keys.len());
    for (idx, key) in keys.iter().enumerate() {
        let canonical = super::super::traits::canonicalize_name(key);
        let kind = kinds.get(idx).copied().unwrap_or(ScalarKind::Utf8);
        let is_nullable = nullable.get(idx).copied().unwrap_or(true);
        columns.push(ColumnInfo {
            original_name: key.clone(),
            canonical_name: canonical.clone(),
            arrow_type: format!("{:?}", scalar_kind_to_arrow(kind)),
            nullable: is_nullable,
        });
        fields.push(Field::new(
            &canonical,
            scalar_kind_to_arrow(kind),
            is_nullable,
        ));
    }
    (Arc::new(Schema::new(fields)), columns)
}

fn yaml_value_to_raw(v: Option<&serde_json::Value>) -> String {
    match v {
        Some(serde_json::Value::Null) | None => String::new(),
        Some(serde_json::Value::String(s)) => s.clone(),
        Some(other) => other.to_string(),
    }
}

fn parse_timestamp_millis(raw: &str) -> Option<i64> {
    if let Ok(dt) = chrono::DateTime::parse_from_rfc3339(raw) {
        return Some(dt.timestamp_millis());
    }
    if let Ok(dt) = chrono::NaiveDateTime::parse_from_str(raw, "%Y-%m-%d %H:%M:%S") {
        return Some(dt.and_utc().timestamp_millis());
    }
    None
}

fn parse_yaml_to_records(
    input: &[u8],
) -> Result<Vec<serde_json::Map<String, serde_json::Value>>, String> {
    // Convert YAML to serde_json::Value via serde
    let yaml_value: yaml_serde::Value =
        yaml_serde::from_slice(input).map_err(|e| format!("yaml parse: {e}"))?;
    let json_value: serde_json::Value =
        serde_json::to_value(yaml_value).map_err(|e| format!("yaml normalize: {e}"))?;

    match json_value {
        serde_json::Value::Array(arr) => arr
            .into_iter()
            .map(|v| match v {
                serde_json::Value::Object(m) => Ok(m),
                other => Err(format!("expected object in yaml array, got {other:?}")),
            })
            .collect(),
        serde_json::Value::Object(map) => {
            let mut lists: Vec<(String, Vec<serde_json::Value>)> = Vec::new();
            for (k, v) in map {
                if let serde_json::Value::Array(arr) = v {
                    lists.push((k, arr));
                }
            }
            if lists.is_empty() {
                return Err("yaml must be a list of maps or a map of lists".to_string());
            }

            let max_len = lists.iter().map(|(_, v)| v.len()).max().unwrap_or(0);
            let mut records = Vec::with_capacity(max_len);
            for i in 0..max_len {
                let mut rec = serde_json::Map::new();
                for (k, arr) in &lists {
                    if i < arr.len() {
                        rec.insert(k.clone(), arr[i].clone());
                    }
                }
                records.push(rec);
            }
            Ok(records)
        }
        _ => Err("yaml must be a list of maps or a map of lists".to_string()),
    }
}

impl FormatReader for YamlReader {
    fn detected_format(&self) -> DetectedFormat {
        DetectedFormat::Yaml
    }

    fn infer_schema(
        &self,
        input: &[u8],
        _filename: Option<&str>,
    ) -> Result<SchemaInference, String> {
        let records = parse_yaml_to_records(input)?;
        if records.is_empty() {
            return Err("no yaml records found".to_string());
        }

        // Collect all unique keys from all records
        let mut seen: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
        for rec in &records {
            for key in rec.keys() {
                seen.insert(key.clone());
            }
        }
        let keys: Vec<String> = seen.into_iter().collect();
        let sample_limit = 512usize;
        let mut kinds = vec![ScalarKind::Null; keys.len()];
        let mut nullable = vec![false; keys.len()];

        for rec in records.iter().take(sample_limit) {
            for (idx, key) in keys.iter().enumerate() {
                let raw = yaml_value_to_raw(rec.get(key));
                let detected = infer_scalar_kind(&raw);
                if detected == ScalarKind::Null {
                    nullable[idx] = true;
                }
                kinds[idx] = promote_kind(kinds[idx], detected);
            }
        }

        for rec in &records {
            for (idx, key) in keys.iter().enumerate() {
                let raw = yaml_value_to_raw(rec.get(key));
                if raw.trim().is_empty() {
                    nullable[idx] = true;
                    continue;
                }
                if !kind_matches(&raw, kinds[idx]) {
                    kinds[idx] = ScalarKind::Utf8;
                }
            }
        }

        let (schema, columns) = canonical_schema(&keys, &kinds, &nullable);

        Ok(SchemaInference {
            schema,
            row_count_estimate: records.len(),
            detected_format: DetectedFormat::Yaml,
            sample_columns: columns,
        })
    }

    fn read_batches(&self, input: &[u8], schema: SchemaRef) -> Result<RecordBatchStream, String> {
        let records = parse_yaml_to_records(input)?;
        let keys: Vec<String> = schema.fields().iter().map(|f| f.name().clone()).collect();

        let mut arrays: Vec<Arc<dyn Array>> = Vec::with_capacity(keys.len());
        for (idx, key) in keys.iter().enumerate() {
            let field = schema.field(idx);
            let dt = field.data_type();
            let nullable = field.is_nullable();
            let array: Arc<dyn Array> = match dt {
                arrow_schema::DataType::Boolean => {
                    let mut b = BooleanBuilder::new();
                    for rec in &records {
                        let raw = yaml_value_to_raw(rec.get(key));
                        if raw.trim().is_empty() {
                            if nullable {
                                b.append_null();
                            } else {
                                b.append_value(false);
                            }
                            continue;
                        }
                        match raw.parse::<bool>() {
                            Ok(v) => b.append_value(v),
                            Err(_) => {
                                if nullable {
                                    b.append_null();
                                } else {
                                    b.append_value(false);
                                }
                            }
                        }
                    }
                    Arc::new(b.finish())
                }
                arrow_schema::DataType::Int64 => {
                    let mut b = Int64Builder::new();
                    for rec in &records {
                        let raw = yaml_value_to_raw(rec.get(key));
                        if raw.trim().is_empty() {
                            if nullable {
                                b.append_null();
                            } else {
                                b.append_value(0);
                            }
                            continue;
                        }
                        match raw.parse::<i64>() {
                            Ok(v) => b.append_value(v),
                            Err(_) => {
                                if nullable {
                                    b.append_null();
                                } else {
                                    b.append_value(0);
                                }
                            }
                        }
                    }
                    Arc::new(b.finish())
                }
                arrow_schema::DataType::Float64 => {
                    let mut b = Float64Builder::new();
                    for rec in &records {
                        let raw = yaml_value_to_raw(rec.get(key));
                        if raw.trim().is_empty() {
                            if nullable {
                                b.append_null();
                            } else {
                                b.append_value(0.0);
                            }
                            continue;
                        }
                        match raw.parse::<f64>() {
                            Ok(v) => b.append_value(v),
                            Err(_) => {
                                if nullable {
                                    b.append_null();
                                } else {
                                    b.append_value(0.0);
                                }
                            }
                        }
                    }
                    Arc::new(b.finish())
                }
                arrow_schema::DataType::Timestamp(_, _) => {
                    let mut b = TimestampMillisecondBuilder::new();
                    for rec in &records {
                        let raw = yaml_value_to_raw(rec.get(key));
                        if raw.trim().is_empty() {
                            if nullable {
                                b.append_null();
                            } else {
                                b.append_value(0);
                            }
                            continue;
                        }
                        match parse_timestamp_millis(&raw) {
                            Some(v) => b.append_value(v),
                            None => {
                                if nullable {
                                    b.append_null();
                                } else {
                                    b.append_value(0);
                                }
                            }
                        }
                    }
                    Arc::new(b.finish())
                }
                _ => {
                    let mut b = StringBuilder::new();
                    for rec in &records {
                        let raw = yaml_value_to_raw(rec.get(key));
                        if raw.is_empty() && nullable {
                            b.append_null();
                        } else {
                            b.append_value(raw);
                        }
                    }
                    Arc::new(b.finish())
                }
            };
            arrays.push(array);
        }

        let batch = RecordBatch::try_new(schema, arrays).map_err(|e| e.to_string())?;
        let stream = futures::stream::iter(vec![Ok(Some(batch))]);
        Ok(stream.boxed())
    }
}
