use std::sync::Arc;

use arrow::record_batch::RecordBatch;
use arrow_json::ReaderBuilder;
use arrow_schema::SchemaRef;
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
