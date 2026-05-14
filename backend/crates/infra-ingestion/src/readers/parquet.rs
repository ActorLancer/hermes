use std::sync::Arc;

use arrow::record_batch::RecordBatch;
use arrow_schema::SchemaRef;
use futures::{StreamExt, stream};
use parquet::arrow::arrow_reader::ParquetRecordBatchReaderBuilder;

use crate::{
    DetectedFormat,
    traits::{ColumnInfo, FormatReader, RecordBatchStream, SchemaInference},
};

pub struct ParquetReader;

fn columns_from_schema(schema: &arrow_schema::Schema) -> Vec<ColumnInfo> {
    schema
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

impl FormatReader for ParquetReader {
    fn detected_format(&self) -> DetectedFormat {
        DetectedFormat::Parquet
    }

    fn infer_schema(
        &self,
        input: &[u8],
        _filename: Option<&str>,
    ) -> Result<SchemaInference, String> {
        let reader_bytes = bytes::Bytes::from(input.to_vec());
        let builder =
            ParquetRecordBatchReaderBuilder::try_new(reader_bytes).map_err(|e| e.to_string())?;
        let parquet_meta = builder.metadata();
        let file_meta = parquet_meta.file_metadata();
        let schema = builder.schema();
        let columns = columns_from_schema(schema);
        let num_rows = file_meta.num_rows() as usize;

        Ok(SchemaInference {
            schema: Arc::new(schema.as_ref().clone()),
            row_count_estimate: num_rows,
            detected_format: DetectedFormat::Parquet,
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
                let reader_bytes = bytes::Bytes::from(data.clone());
                let builder = ParquetRecordBatchReaderBuilder::try_new(reader_bytes)
                    .map_err(|e| e.to_string())?;
                let mut reader = builder.build().map_err(|e| e.to_string())?;
                let mut batches: Vec<RecordBatch> = Vec::new();
                while let Some(Ok(b)) = reader.next() {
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
