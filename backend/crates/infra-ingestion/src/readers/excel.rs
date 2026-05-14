use std::sync::Arc;

use arrow::array::{Array, StringBuilder};
use arrow::record_batch::RecordBatch;
use arrow_schema::{DataType, Field, Schema, SchemaRef};
use calamine::{Reader, open_workbook_auto_from_rs};
use futures::{StreamExt, stream};

use crate::{
    DetectedFormat,
    traits::{ColumnInfo, FormatReader, RecordBatchStream, SchemaInference},
};

pub struct ExcelReader {
    pub sample_rows_per_sheet: usize,
}

impl Default for ExcelReader {
    fn default() -> Self {
        Self {
            sample_rows_per_sheet: 5_000,
        }
    }
}

fn canonical_schema(excel_headers: &[String]) -> (SchemaRef, Vec<ColumnInfo>) {
    let mut fields = Vec::with_capacity(excel_headers.len());
    let mut columns = Vec::with_capacity(excel_headers.len());
    for (idx, name) in excel_headers.iter().enumerate() {
        let canonical = super::super::traits::canonicalize_name(name);
        columns.push(ColumnInfo {
            original_name: name.clone(),
            canonical_name: canonical.clone(),
            arrow_type: "Utf8".to_string(),
            nullable: true,
        });
        fields.push(Field::new(&canonical, DataType::Utf8, true));
        let _ = idx;
    }
    (Arc::new(Schema::new(fields)), columns)
}

impl FormatReader for ExcelReader {
    fn detected_format(&self) -> DetectedFormat {
        DetectedFormat::Excel
    }

    fn infer_schema(
        &self,
        input: &[u8],
        _filename: Option<&str>,
    ) -> Result<SchemaInference, String> {
        let mut wb =
            open_workbook_auto_from_rs(std::io::Cursor::new(input)).map_err(|e| e.to_string())?;
        let sheets: Vec<String> = wb.sheet_names().to_vec();
        if sheets.is_empty() {
            return Err("excel workbook has no sheets".to_string());
        }

        let range = wb.worksheet_range(&sheets[0]).map_err(|e| e.to_string())?;
        let mut rows_iter = range.rows();
        let header_row = rows_iter.next().ok_or("empty sheet".to_string())?;
        let headers: Vec<String> = header_row.iter().map(|c| c.to_string()).collect();

        let (schema, columns) = canonical_schema(&headers);

        Ok(SchemaInference {
            schema,
            row_count_estimate: self.sample_rows_per_sheet,
            detected_format: DetectedFormat::Excel,
            sample_columns: columns,
        })
    }

    fn read_batches(&self, input: &[u8], schema: SchemaRef) -> Result<RecordBatchStream, String> {
        let data = input.to_vec();
        let sch = schema.clone();
        let stream = stream::unfold((data, sch, false), move |(data, sch, done)| {
            if done {
                return futures::future::ready(None);
            }

            let result: Result<Option<RecordBatch>, String> = (|| {
                let mut wb = open_workbook_auto_from_rs(std::io::Cursor::new(data.as_slice()))
                    .map_err(|e| e.to_string())?;
                let sheets: Vec<String> = wb.sheet_names().to_vec();
                if sheets.is_empty() {
                    return Ok(None);
                }

                let range = wb.worksheet_range(&sheets[0]).map_err(|e| e.to_string())?;
                let mut rows_iter = range.rows();
                let header_row = rows_iter.next().ok_or("empty sheet".to_string())?;
                let header_count = header_row.len();

                let mut cols: Vec<StringBuilder> =
                    (0..header_count).map(|_| StringBuilder::new()).collect();

                for row in rows_iter {
                    for (i, cell) in row.iter().enumerate() {
                        if let Some(builder) = cols.get_mut(i) {
                            builder.append_value(cell.to_string());
                        }
                    }
                }

                let arrays: Vec<Arc<dyn Array>> = cols
                    .into_iter()
                    .map(|mut b| Arc::new(b.finish()) as Arc<dyn Array>)
                    .collect();

                if arrays.is_empty() {
                    return Ok(None);
                }

                Ok(Some(
                    RecordBatch::try_new(sch.clone(), arrays).map_err(|e| e.to_string())?,
                ))
            })();

            futures::future::ready(Some((result, (data, sch, true))))
        });
        Ok(stream.boxed())
    }
}
