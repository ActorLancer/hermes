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

fn build_schema_and_columns(headers: &[String]) -> (SchemaRef, Vec<ColumnInfo>) {
    let fields: Vec<arrow_schema::Field> = headers
        .iter()
        .map(|name| {
            let canonical = super::super::traits::canonicalize_name(name);
            arrow_schema::Field::new(&canonical, arrow_schema::DataType::Utf8, true)
        })
        .collect();
    let schema = Arc::new(arrow_schema::Schema::new(fields));
    let columns = super::super::traits::columns_from_schema(&schema);
    (schema, columns)
}

impl CsvReader {
    fn read_csv_headers(&self, input: &[u8]) -> Result<Vec<String>, String> {
        let mut rdr = csv::ReaderBuilder::new()
            .has_headers(false)
            .delimiter(self.delimiter)
            .from_reader(input);
        let first = rdr
            .records()
            .next()
            .ok_or("empty csv")?
            .map_err(|e| e.to_string())?;
        Ok(first.iter().map(|s| s.to_string()).collect())
    }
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
        let headers = self.read_csv_headers(input)?;
        let (schema, columns) = build_schema_and_columns(&headers);

        if columns.is_empty() {
            return Err("csv file has no columns".to_string());
        }

        Ok(SchemaInference {
            schema,
            row_count_estimate: self.batch_size,
            detected_format: DetectedFormat::Csv,
            sample_columns: columns,
        })
    }

    fn read_batches(&self, input: &[u8], schema: SchemaRef) -> Result<RecordBatchStream, String> {
        let data = input.to_vec();
        let has_header = self.has_header;
        let delimiter = self.delimiter;
        let batch_size = self.batch_size;
        let sch = schema.clone();
        let stream = stream::unfold((data, false), move |(data, done)| {
            if done {
                return futures::future::ready(None);
            }
            let result: Result<Option<RecordBatch>, String> = (|| {
                let mut rdr = ReaderBuilder::new(sch.clone())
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
