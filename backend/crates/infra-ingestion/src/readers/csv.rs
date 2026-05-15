use std::sync::Arc;

use arrow::record_batch::RecordBatch;
use arrow_csv::ReaderBuilder;
use arrow_schema::Field;
use arrow_schema::SchemaRef;
use futures::{StreamExt, stream};

use crate::{
    DetectedFormat,
    traits::{
        FormatReader, RecordBatchStream, ScalarKind, SchemaInference, infer_scalar_kind,
        kind_matches, promote_kind, scalar_kind_to_arrow,
    },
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

        let mut sample_rdr = csv::ReaderBuilder::new()
            .has_headers(self.has_header)
            .delimiter(self.delimiter)
            .from_reader(input);
        let sample_limit = 512usize;
        let mut kinds = vec![ScalarKind::Null; headers.len()];
        let mut nullable = vec![false; headers.len()];
        let mut row_count = 0usize;
        for result in sample_rdr.records().take(sample_limit) {
            let record = result.map_err(|e| e.to_string())?;
            row_count += 1;
            for (idx, cell) in record.iter().enumerate().take(headers.len()) {
                let detected = infer_scalar_kind(cell);
                if detected == ScalarKind::Null {
                    nullable[idx] = true;
                }
                kinds[idx] = promote_kind(kinds[idx], detected);
            }
        }

        let mut full_rdr = csv::ReaderBuilder::new()
            .has_headers(self.has_header)
            .delimiter(self.delimiter)
            .from_reader(input);
        for result in full_rdr.records() {
            let record = result.map_err(|e| e.to_string())?;
            for (idx, cell) in record.iter().enumerate().take(headers.len()) {
                if cell.trim().is_empty() {
                    nullable[idx] = true;
                    continue;
                }
                if !kind_matches(cell, kinds[idx]) {
                    kinds[idx] = ScalarKind::Utf8;
                }
            }
        }

        let fields: Vec<Field> = headers
            .iter()
            .enumerate()
            .map(|(idx, name)| {
                let canonical = super::super::traits::canonicalize_name(name);
                Field::new(&canonical, scalar_kind_to_arrow(kinds[idx]), nullable[idx])
            })
            .collect();
        let schema = Arc::new(arrow_schema::Schema::new(fields));
        let columns = super::super::traits::columns_from_schema(&schema);

        if columns.is_empty() {
            return Err("csv file has no columns".to_string());
        }

        Ok(SchemaInference {
            schema,
            row_count_estimate: row_count.max(1),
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn infer_schema_promotes_numeric_and_boolean_types() {
        let reader = CsvReader::default();
        let input = b"id,score,active,created_at,name\n1,98.5,true,2026-01-01T01:02:03Z,Alice\n2,70.1,false,2026-01-02T08:00:00Z,Bob\n";
        let inferred = reader
            .infer_schema(input, Some("users.csv"))
            .expect("schema inferred");

        let field_types = inferred
            .schema
            .fields()
            .iter()
            .map(|f| format!("{:?}", f.data_type()))
            .collect::<Vec<_>>();
        assert_eq!(field_types[0], "Int64");
        assert_eq!(field_types[1], "Float64");
        assert_eq!(field_types[2], "Boolean");
        assert!(field_types[3].contains("Timestamp"));
        assert_eq!(field_types[4], "Utf8");
    }

    #[test]
    fn infer_schema_falls_back_to_utf8_when_full_validation_fails() {
        let reader = CsvReader::default();
        let input = b"mixed\n1\n2\nthree\n";
        let inferred = reader
            .infer_schema(input, Some("mixed.csv"))
            .expect("schema");
        let first = inferred.schema.field(0);
        assert_eq!(format!("{:?}", first.data_type()), "Utf8");
        assert!(!first.is_nullable());
    }
}
