use std::sync::Arc;

use arrow::array::{Array, StringBuilder};
use arrow::record_batch::RecordBatch;
use arrow_schema::{DataType, Field, Schema, SchemaRef};
use futures::StreamExt;

use crate::{
    DetectedFormat,
    traits::{ColumnInfo, FormatReader, RecordBatchStream, SchemaInference},
};

pub struct YamlReader;

fn canonical_schema(keys: &[String]) -> (SchemaRef, Vec<ColumnInfo>) {
    let mut fields = Vec::with_capacity(keys.len());
    let mut columns = Vec::with_capacity(keys.len());
    for key in keys {
        let canonical = super::super::traits::canonicalize_name(key);
        columns.push(ColumnInfo {
            original_name: key.clone(),
            canonical_name: canonical.clone(),
            arrow_type: "Utf8".to_string(),
            nullable: true,
        });
        fields.push(Field::new(&canonical, DataType::Utf8, true));
    }
    (Arc::new(Schema::new(fields)), columns)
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
        let (schema, columns) = canonical_schema(&keys);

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

        let mut builders: Vec<StringBuilder> = keys.iter().map(|_| StringBuilder::new()).collect();

        for rec in &records {
            for (i, key) in keys.iter().enumerate() {
                if let Some(builder) = builders.get_mut(i) {
                    match rec.get(key) {
                        Some(serde_json::Value::String(s)) => builder.append_value(s),
                        Some(v) => builder.append_value(v.to_string()),
                        None => builder.append_null(),
                    }
                }
            }
        }

        let arrays: Vec<Arc<dyn Array>> = builders
            .into_iter()
            .map(|mut b| Arc::new(b.finish()) as Arc<dyn Array>)
            .collect();

        let batch = RecordBatch::try_new(schema, arrays).map_err(|e| e.to_string())?;
        let stream = futures::stream::iter(vec![Ok(Some(batch))]);
        Ok(stream.boxed())
    }
}
