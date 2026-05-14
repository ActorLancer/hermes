use std::sync::Arc;

use arrow::record_batch::RecordBatch;
use arrow_csv::ReaderBuilder;
use arrow_schema::SchemaRef;
use futures::{StreamExt, stream};

use crate::{
    DetectedFormat,
    traits::{ColumnInfo, FormatReader, RecordBatchStream, SchemaInference},
};

pub struct CsvReader {
    pub has_header: bool,
    pub delimiter: u8,
    pub batch_size: usize,
}

impl Default for CsvReader {
    fn default() -> Self {
        Self {
            has_header: true,
            delimiter: b',',
            batch_size: 8096,
        }
    }
}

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

impl FormatReader for CsvReader {
    fn detected_format(&self) -> DetectedFormat {
        DetectedFormat::Csv
    }

    fn infer_schema(
        &self,
        input: &[u8],
        _filename: Option<&str>,
    ) -> Result<SchemaInference, String> {
        let mut rdr = ReaderBuilder::new(Arc::new(arrow_schema::Schema::empty()))
            .with_header(self.has_header)
            .with_delimiter(self.delimiter)
            .with_batch_size(self.batch_size)
            .build(std::io::Cursor::new(input))
            .map_err(|e| e.to_string())?;

        let schema = rdr.schema();
        let columns = columns_from_schema(&schema);

        // Approximate row count from first batch
        let has_data = rdr.next().is_some();
        let estimate = if has_data { self.batch_size } else { 0 };

        Ok(SchemaInference {
            schema,
            row_count_estimate: estimate,
            detected_format: DetectedFormat::Csv,
            sample_columns: columns,
        })
    }

    fn read_batches(&self, input: &[u8], _schema: SchemaRef) -> Result<RecordBatchStream, String> {
        let data = input.to_vec();
        let has_header = self.has_header;
        let delimiter = self.delimiter;
        let batch_size = self.batch_size;
        let stream = stream::unfold((data, false), move |(data, done)| {
            if done {
                return futures::future::ready(None);
            }
            let result: Result<Option<RecordBatch>, String> = (|| {
                let mut rdr = ReaderBuilder::new(Arc::new(arrow_schema::Schema::empty()))
                    .with_header(has_header)
                    .with_delimiter(delimiter)
                    .with_batch_size(batch_size)
                    .build(std::io::Cursor::new(data.as_slice()))
                    .map_err(|e| e.to_string())?;
                let mut batches: Vec<RecordBatch> = Vec::new();
                while let Some(Ok(b)) = rdr.next() {
                    batches.push(b);
                }
                if batches.is_empty() {
                    Ok(None)
                } else {
                    let merged = arrow::compute::concat_batches(&batches[0].schema(), &batches)
                        .map_err(|e| e.to_string())?;
                    Ok(Some(merged))
                }
            })();
            futures::future::ready(Some((result, (data, true))))
        });
        Ok(stream.boxed())
    }
}
