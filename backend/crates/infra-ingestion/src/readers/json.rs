use std::sync::Arc;

use arrow::array::{Array, StringBuilder};
use arrow::record_batch::RecordBatch;
use arrow_json::ReaderBuilder;
use arrow_schema::{DataType, Field, Schema, SchemaRef};
use futures::{StreamExt, stream};

use crate::{
    DetectedFormat,
    traits::{ColumnInfo, FormatReader, RecordBatchStream, SchemaInference},
};

pub struct JsonReader;
pub struct NdjsonReader;

fn json_schema_from_batch(batch: &RecordBatch) -> Vec<ColumnInfo> {
    batch
        .schema()
        .fields()
        .iter()
        .map(|field| {
            let canonical = super::super::traits::canonicalize_name(field.name());
            ColumnInfo {
                original_name: field.name().clone(),
                canonical_name: canonical.clone(),
                arrow_type: format!("{:?}", field.data_type()),
                nullable: field.is_nullable(),
            }
        })
        .collect()
}

fn read_json_batches_impl(input: &[u8]) -> Result<(Vec<RecordBatch>, Vec<ColumnInfo>), String> {
    // Try JSON array first (serde_json), fall back to NDJSON (arrow-json).
    if let Ok(records) = parse_json_array(input) {
        if records.is_empty() {
            return Err("no json records found".to_string());
        }
        let (batch, columns) = records_to_batch(&records)?;
        return Ok((vec![batch], columns));
    }

    // Fallback: NDJSON parsing via arrow-json.
    let mut rdr = ReaderBuilder::new(Arc::new(arrow_schema::Schema::empty()))
        .build(std::io::Cursor::new(input))
        .map_err(|e| e.to_string())?;

    let mut batches: Vec<RecordBatch> = Vec::new();
    while let Some(Ok(batch)) = rdr.next() {
        batches.push(batch);
    }

    if batches.is_empty() {
        return Err("no json records found".to_string());
    }

    let columns = json_schema_from_batch(&batches[0]);
    Ok((batches, columns))
}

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

fn records_to_batch(
    records: &[serde_json::Map<String, serde_json::Value>],
) -> Result<(RecordBatch, Vec<ColumnInfo>), String> {
    // Collect all unique keys.
    let keys: Vec<String> = records
        .iter()
        .flat_map(|r| r.keys().cloned())
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect();

    if keys.is_empty() {
        return Err("no columns in json records".to_string());
    }

    let mut cols: Vec<StringBuilder> = keys.iter().map(|_| StringBuilder::new()).collect();
    for rec in records {
        for (i, key) in keys.iter().enumerate() {
            if let Some(builder) = cols.get_mut(i) {
                match rec.get(key) {
                    Some(serde_json::Value::String(s)) => builder.append_value(s),
                    Some(v) => builder.append_value(v.to_string()),
                    None => builder.append_null(),
                }
            }
        }
    }

    let arrays: Vec<Arc<dyn Array>> = cols
        .into_iter()
        .map(|mut b| Arc::new(b.finish()) as Arc<dyn Array>)
        .collect();

    let fields: Vec<Field> = keys
        .iter()
        .map(|k| {
            let canonical = super::super::traits::canonicalize_name(k);
            Field::new(&canonical, DataType::Utf8, true)
        })
        .collect();

    let columns: Vec<ColumnInfo> = keys
        .iter()
        .map(|k| {
            let canonical = super::super::traits::canonicalize_name(k);
            ColumnInfo {
                original_name: k.clone(),
                canonical_name: canonical,
                arrow_type: "Utf8".to_string(),
                nullable: true,
            }
        })
        .collect();

    let schema = Arc::new(Schema::new(fields));
    let batch = RecordBatch::try_new(schema, arrays).map_err(|e| e.to_string())?;
    Ok((batch, columns))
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
        let (batches, columns) = read_json_batches_impl(input)?;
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
                // Try JSON array first.
                if let Ok(records) = parse_json_array(data.as_slice()) {
                    if records.is_empty() {
                        return Ok(None);
                    }
                    let (batch, _) = records_to_batch(&records)?;
                    return Ok(Some(batch));
                }
                // Fallback: NDJSON.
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
            })();
            futures::future::ready(Some((result, (data, true))))
        });
        Ok(stream.boxed())
    }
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
        JsonReader.infer_schema(input, _filename).map(|mut s| {
            s.detected_format = DetectedFormat::Ndjson;
            s
        })
    }

    fn read_batches(&self, input: &[u8], schema: SchemaRef) -> Result<RecordBatchStream, String> {
        JsonReader.read_batches(input, schema)
    }
}
