use std::sync::Arc;

use arrow::array::{
    Array, BooleanBuilder, Float64Builder, Int64Builder, StringBuilder, TimestampMillisecondBuilder,
};
use arrow::record_batch::RecordBatch;
use arrow_json::ReaderBuilder;
use arrow_schema::{Field, Schema, SchemaRef};
use futures::{StreamExt, stream};

use crate::{
    DetectedFormat,
    traits::{
        ColumnInfo, FormatReader, RecordBatchStream, ScalarKind, SchemaInference,
        infer_scalar_kind, kind_matches, promote_kind, scalar_kind_to_arrow,
    },
};

pub struct JsonReader;
pub struct NdjsonReader;

fn parse_json_array(
    input: &[u8],
) -> Result<Vec<serde_json::Map<String, serde_json::Value>>, String> {
    let value: serde_json::Value =
        serde_json::from_slice(input).map_err(|_| "not json".to_string())?;
    match value {
        serde_json::Value::Array(arr) => arr
            .into_iter()
            .map(|v| match v {
                serde_json::Value::Object(m) => Ok(m),
                _ => Err("array element is not an object".to_string()),
            })
            .collect(),
        _ => Err("not a json array".to_string()),
    }
}

fn collect_keys(records: &[serde_json::Map<String, serde_json::Value>]) -> Vec<String> {
    records
        .iter()
        .flat_map(|r| r.keys().cloned())
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect()
}

fn json_records_to_batches_typed(
    records: &[serde_json::Map<String, serde_json::Value>],
    keys: &[String],
    kinds: &[ScalarKind],
    nullable_flags: &[bool],
) -> Result<(Vec<RecordBatch>, Vec<ColumnInfo>), String> {
    if records.is_empty() || keys.is_empty() {
        return Err("no json records or columns".to_string());
    }

    let mut typed_arrays: Vec<Arc<dyn Array>> = Vec::new();
    for (idx, key) in keys.iter().enumerate() {
        let kind = kinds.get(idx).copied().unwrap_or(ScalarKind::Utf8);
        let nullable = nullable_flags.get(idx).copied().unwrap_or(true);
        let array = build_typed_array(records, key, kind, nullable)?;
        typed_arrays.push(Arc::from(array));
    }

    let fields: Vec<Field> = keys
        .iter()
        .enumerate()
        .map(|(idx, k)| {
            let canonical = super::super::traits::canonicalize_name(k);
            let kind = kinds.get(idx).copied().unwrap_or(ScalarKind::Utf8);
            let nullable = nullable_flags.get(idx).copied().unwrap_or(true);
            Field::new(&canonical, scalar_kind_to_arrow(kind), nullable)
        })
        .collect();

    let columns: Vec<ColumnInfo> = fields
        .iter()
        .enumerate()
        .map(|(i, f)| ColumnInfo {
            original_name: keys[i].clone(),
            canonical_name: f.name().clone(),
            arrow_type: format!("{:?}", f.data_type()),
            nullable: f.is_nullable(),
        })
        .collect();

    let schema = Arc::new(Schema::new(fields));
    let batch = RecordBatch::try_new(schema, typed_arrays).map_err(|e| e.to_string())?;
    Ok((vec![batch], columns))
}

fn build_typed_array(
    records: &[serde_json::Map<String, serde_json::Value>],
    key: &str,
    kind: ScalarKind,
    nullable: bool,
) -> Result<Box<dyn Array>, String> {
    match kind {
        ScalarKind::Null | ScalarKind::Utf8 => {
            let mut builder = StringBuilder::new();
            for rec in records {
                match rec.get(key) {
                    Some(serde_json::Value::String(s)) => builder.append_value(s),
                    Some(v) => builder.append_value(v.to_string()),
                    None => {
                        if nullable {
                            builder.append_null();
                        } else {
                            builder.append_value("");
                        }
                    }
                }
            }
            Ok(Box::new(builder.finish()))
        }
        ScalarKind::Boolean => {
            let mut builder = BooleanBuilder::new();
            for rec in records {
                match rec.get(key).and_then(|v| v.as_bool()) {
                    Some(b) => builder.append_value(b),
                    _ => {
                        if nullable {
                            builder.append_null();
                        } else {
                            builder.append_value(false);
                        }
                    }
                }
            }
            Ok(Box::new(builder.finish()))
        }
        ScalarKind::Int64 => {
            let mut builder = Int64Builder::new();
            for rec in records {
                match rec.get(key).and_then(|v| v.as_i64()) {
                    Some(n) => builder.append_value(n),
                    _ => {
                        if nullable {
                            builder.append_null();
                        } else {
                            builder.append_value(0);
                        }
                    }
                }
            }
            Ok(Box::new(builder.finish()))
        }
        ScalarKind::Float64 => {
            let mut builder = Float64Builder::new();
            for rec in records {
                match rec.get(key).and_then(|v| v.as_f64()) {
                    Some(n) => builder.append_value(n),
                    _ => {
                        if nullable {
                            builder.append_null();
                        } else {
                            builder.append_value(0.0);
                        }
                    }
                }
            }
            Ok(Box::new(builder.finish()))
        }
        ScalarKind::Timestamp => {
            let mut builder = TimestampMillisecondBuilder::new();
            for rec in records {
                match rec.get(key).and_then(|v| v.as_str()) {
                    Some(s) => {
                        if let Ok(dt) = chrono::DateTime::parse_from_rfc3339(s) {
                            builder.append_value(dt.timestamp_millis());
                        } else if let Ok(dt) =
                            chrono::NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M:%S")
                        {
                            builder.append_value(dt.and_utc().timestamp_millis());
                        } else {
                            if nullable {
                                builder.append_null();
                            } else {
                                builder.append_value(0);
                            }
                        }
                    }
                    _ => {
                        if nullable {
                            builder.append_null();
                        } else {
                            builder.append_value(0);
                        }
                    }
                }
            }
            Ok(Box::new(builder.finish()))
        }
    }
}

fn json_value_to_string(v: &serde_json::Value) -> String {
    match v {
        serde_json::Value::Null => String::new(),
        serde_json::Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

impl FormatReader for JsonReader {
    fn detected_format(&self) -> DetectedFormat {
        DetectedFormat::Json
    }

    fn infer_schema(
        &self,
        input: &[u8],
        _filename: Option<&str>,
    ) -> Result<SchemaInference, String> {
        let records = parse_json_array(input)?;
        if records.is_empty() {
            return Err("no json records found".to_string());
        }

        let keys = collect_keys(&records);
        if keys.is_empty() {
            return Err("no columns in json records".to_string());
        }

        // Two-phase inference: sample then full validation
        let sample_limit = 512usize;
        let mut kinds = vec![ScalarKind::Null; keys.len()];
        let mut nullable = vec![false; keys.len()];

        for rec in records.iter().take(sample_limit) {
            for (idx, key) in keys.iter().enumerate() {
                let raw = rec
                    .get(key)
                    .map(json_value_to_string)
                    .unwrap_or_default();
                let detected = infer_scalar_kind(&raw);
                if detected == ScalarKind::Null {
                    nullable[idx] = true;
                }
                kinds[idx] = promote_kind(kinds[idx], detected);
            }
        }

        // Full validation pass
        for rec in &records {
            for (idx, key) in keys.iter().enumerate() {
                let raw = rec
                    .get(key)
                    .map(json_value_to_string)
                    .unwrap_or_default();
                if raw.is_empty() {
                    nullable[idx] = true;
                    continue;
                }
                if !kind_matches(&raw, kinds[idx]) {
                    kinds[idx] = ScalarKind::Utf8;
                }
            }
        }

        let (batches, columns) = json_records_to_batches_typed(&records, &keys, &kinds, &nullable)?;
        let merged = if batches.len() > 1 {
            arrow::compute::concat_batches(&batches[0].schema(), &batches)
                .map_err(|e| e.to_string())?
        } else {
            batches.into_iter().next().unwrap()
        };

        Ok(SchemaInference {
            schema: merged.schema(),
            row_count_estimate: merged.num_rows(),
            detected_format: DetectedFormat::Json,
            sample_columns: columns,
        })
    }

    fn read_batches(&self, input: &[u8], _schema: SchemaRef) -> Result<RecordBatchStream, String> {
        let data = input.to_vec();
        let stream = stream::unfold((data, false), move |(data, done)| {
            if done {
                return futures::future::ready(None);
            }
            let result: Result<Option<RecordBatch>, String> = (|| {
                if let Ok(records) = parse_json_array(data.as_slice()) {
                    if records.is_empty() {
                        return Ok(None);
                    }
                    let keys = collect_keys(&records);
                    let kinds = vec![ScalarKind::Utf8; keys.len()];
                    let nullable = vec![true; keys.len()];
                    let (mut batches, _) =
                        json_records_to_batches_typed(&records, &keys, &kinds, &nullable)?;
                    Ok(Some(batches.remove(0)))
                } else {
                    // NDJSON fallback
                    let mut rdr = ReaderBuilder::new(Arc::new(arrow_schema::Schema::empty()))
                        .build(std::io::Cursor::new(data.as_slice()))
                        .map_err(|e| e.to_string())?;
                    let mut batches: Vec<RecordBatch> = Vec::new();
                    while let Some(Ok(b)) = rdr.next() {
                        batches.push(b);
                    }
                    if batches.is_empty() {
                        Ok(None)
                    } else if batches.len() == 1 {
                        Ok(Some(batches.into_iter().next().unwrap()))
                    } else {
                        arrow::compute::concat_batches(&batches[0].schema(), &batches)
                            .map_err(|e| e.to_string())
                            .map(Some)
                    }
                }
            })();
            futures::future::ready(Some((result, (data, true))))
        });
        Ok(stream.boxed())
    }
}

fn parse_ndjson_records(
    input: &[u8],
) -> Result<Vec<serde_json::Map<String, serde_json::Value>>, String> {
    let text = std::str::from_utf8(input).map_err(|e| e.to_string())?;
    let mut records = Vec::new();
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let value: serde_json::Value = serde_json::from_str(trimmed).map_err(|e| e.to_string())?;
        match value {
            serde_json::Value::Object(m) => records.push(m),
            _ => return Err("ndjson line is not an object".to_string()),
        }
    }
    if records.is_empty() {
        return Err("no ndjson records found".to_string());
    }
    Ok(records)
}

impl FormatReader for NdjsonReader {
    fn detected_format(&self) -> DetectedFormat {
        DetectedFormat::Ndjson
    }

    fn infer_schema(
        &self,
        input: &[u8],
        _filename: Option<&str>,
    ) -> Result<SchemaInference, String> {
        let records = parse_ndjson_records(input)?;
        let keys = collect_keys(&records);
        if keys.is_empty() {
            return Err("no columns in ndjson records".to_string());
        }

        // Two-phase inference: sample then full validation
        let sample_limit = 512usize;
        let mut kinds = vec![ScalarKind::Null; keys.len()];
        let mut nullable = vec![false; keys.len()];

        for rec in records.iter().take(sample_limit) {
            for (idx, key) in keys.iter().enumerate() {
                let raw = rec
                    .get(key)
                    .map(json_value_to_string)
                    .unwrap_or_default();
                let detected = infer_scalar_kind(&raw);
                if detected == ScalarKind::Null {
                    nullable[idx] = true;
                }
                kinds[idx] = promote_kind(kinds[idx], detected);
            }
        }

        // Full validation pass
        for rec in &records {
            for (idx, key) in keys.iter().enumerate() {
                let raw = rec
                    .get(key)
                    .map(json_value_to_string)
                    .unwrap_or_default();
                if raw.is_empty() {
                    nullable[idx] = true;
                    continue;
                }
                if !kind_matches(&raw, kinds[idx]) {
                    kinds[idx] = ScalarKind::Utf8;
                }
            }
        }

        let (batches, columns) = json_records_to_batches_typed(&records, &keys, &kinds, &nullable)?;
        let merged = if batches.len() > 1 {
            arrow::compute::concat_batches(&batches[0].schema(), &batches)
                .map_err(|e| e.to_string())?
        } else {
            batches.into_iter().next().unwrap()
        };

        Ok(SchemaInference {
            schema: merged.schema(),
            row_count_estimate: merged.num_rows(),
            detected_format: DetectedFormat::Ndjson,
            sample_columns: columns,
        })
    }

    fn read_batches(&self, input: &[u8], schema: SchemaRef) -> Result<RecordBatchStream, String> {
        JsonReader.read_batches(input, schema)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_array_infers_types() {
        let reader = JsonReader;
        let input = br#"[
            {"id": 1, "score": 98.5, "active": true, "created": "2026-01-01T01:02:03Z", "name": "Alice"},
            {"id": 2, "score": 70.1, "active": false, "created": "2026-01-02T08:00:00Z", "name": "Bob"},
            {"id": 3, "score": 55.0, "active": true, "created": "2026-01-03T12:00:00Z", "name": "Carol"}
        ]"#;

        let inferred = reader
            .infer_schema(input, Some("data.json"))
            .expect("schema");

        let field_types = inferred
            .schema
            .fields()
            .iter()
            .map(|f| format!("{:?}", f.data_type()))
            .collect::<Vec<_>>();

        assert_eq!(
            field_types.iter().filter(|t| t.contains("Int64")).count(),
            1
        );
        assert_eq!(
            field_types.iter().filter(|t| t.contains("Float64")).count(),
            1
        );
        assert_eq!(field_types.iter().filter(|t| t == &"Boolean").count(), 1);
        assert!(field_types.iter().any(|t| t.contains("Timestamp")));
        assert_eq!(field_types.iter().filter(|t| t == &"Utf8").count(), 1);
    }

    #[test]
    fn json_infers_utf8_for_mixed_column() {
        let reader = JsonReader;
        let input = br#"[
            {"mixed": 1},
            {"mixed": "hello"}
        ]"#;

        let inferred = reader.infer_schema(input, None).expect("schema");
        let first = inferred.schema.field(0);
        assert_eq!(format!("{:?}", first.data_type()), "Utf8");
        // Not nullable: no null values in the data
        assert!(!first.is_nullable());
    }

    #[test]
    fn json_nullable_detection() {
        let reader = JsonReader;
        let input = br#"[
            {"val": 10},
            {"val": null},
            {"val": 30}
        ]"#;

        let inferred = reader.infer_schema(input, None).expect("schema");
        let field = inferred.schema.field(0);
        assert_eq!(format!("{:?}", field.data_type()), "Int64");
        assert!(field.is_nullable());
    }
}
