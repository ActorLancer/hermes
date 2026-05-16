use std::sync::Arc;

use arrow::array::{
    Array, BooleanBuilder, Float64Builder, Int64Builder, StringBuilder, TimestampMillisecondBuilder,
};
use arrow::record_batch::RecordBatch;
use arrow_schema::{DataType, Field, Schema, SchemaRef};
use calamine::{Reader, open_workbook_auto_from_rs};
use futures::{StreamExt, stream};

use crate::{
    DetectedFormat,
    traits::{
        ColumnInfo, FormatReader, RecordBatchStream, ScalarKind, SchemaInference,
        infer_scalar_kind, kind_matches, promote_kind, scalar_kind_to_arrow,
    },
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

fn canonical_schema(
    excel_headers: &[String],
    kinds: &[ScalarKind],
    nullable: &[bool],
) -> (SchemaRef, Vec<ColumnInfo>) {
    let mut fields = Vec::with_capacity(excel_headers.len());
    let mut columns = Vec::with_capacity(excel_headers.len());
    for (idx, name) in excel_headers.iter().enumerate() {
        let canonical = super::super::traits::canonicalize_name(name);
        let kind = kinds.get(idx).copied().unwrap_or(ScalarKind::Utf8);
        let is_nullable = nullable.get(idx).copied().unwrap_or(true);
        columns.push(ColumnInfo {
            original_name: name.clone(),
            canonical_name: canonical.clone(),
            arrow_type: format!("{:?}", scalar_kind_to_arrow(kind)),
            nullable: is_nullable,
        });
        fields.push(Field::new(
            &canonical,
            scalar_kind_to_arrow(kind),
            is_nullable,
        ));
        let _ = idx;
    }
    (Arc::new(Schema::new(fields)), columns)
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
        if headers.is_empty() {
            return Err("excel sheet has no headers".to_string());
        }

        let mut kinds = vec![ScalarKind::Null; headers.len()];
        let mut nullable = vec![false; headers.len()];
        let sample_limit = 512usize;

        for row in rows_iter.clone().take(sample_limit) {
            for idx in 0..headers.len() {
                let raw = row.get(idx).map(|c| c.to_string()).unwrap_or_default();
                let detected = infer_scalar_kind(&raw);
                if detected == ScalarKind::Null {
                    nullable[idx] = true;
                }
                kinds[idx] = promote_kind(kinds[idx], detected);
            }
        }

        for row in rows_iter {
            for idx in 0..headers.len() {
                let raw = row.get(idx).map(|c| c.to_string()).unwrap_or_default();
                if raw.trim().is_empty() {
                    nullable[idx] = true;
                    continue;
                }
                if !kind_matches(&raw, kinds[idx]) {
                    kinds[idx] = ScalarKind::Utf8;
                }
            }
        }

        let (schema, columns) = canonical_schema(&headers, &kinds, &nullable);

        Ok(SchemaInference {
            schema,
            row_count_estimate: range.rows().count().saturating_sub(1),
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

                let mut values: Vec<Vec<String>> = vec![Vec::new(); header_count];
                for row in rows_iter {
                    for (idx, bucket) in values.iter_mut().enumerate().take(header_count) {
                        let v = row.get(idx).map(|c| c.to_string()).unwrap_or_default();
                        bucket.push(v);
                    }
                }

                let mut arrays: Vec<Arc<dyn Array>> = Vec::with_capacity(header_count);
                for (idx, col) in values.iter().enumerate().take(header_count) {
                    let field = sch.field(idx);
                    let is_nullable = field.is_nullable();
                    let dt = field.data_type();

                    // TODO: 类型推断匹配不够完整，不能完全覆盖所有情况
                    let array: Arc<dyn Array> = match dt {
                        DataType::Boolean => {
                            let mut b = BooleanBuilder::new();
                            for raw in col {
                                if raw.trim().is_empty() {
                                    if is_nullable {
                                        b.append_null();
                                    } else {
                                        b.append_value(false);
                                    }
                                    continue;
                                }
                                match raw.parse::<bool>() {
                                    Ok(v) => b.append_value(v),
                                    Err(_) => {
                                        if is_nullable {
                                            b.append_null();
                                        } else {
                                            b.append_value(false);
                                        }
                                    }
                                }
                            }
                            Arc::new(b.finish())
                        }
                        DataType::Int64 => {
                            let mut b = Int64Builder::new();
                            for raw in col {
                                if raw.trim().is_empty() {
                                    if is_nullable {
                                        b.append_null();
                                    } else {
                                        b.append_value(0);
                                    }
                                    continue;
                                }
                                match raw.parse::<i64>() {
                                    Ok(v) => b.append_value(v),
                                    Err(_) => {
                                        if is_nullable {
                                            b.append_null();
                                        } else {
                                            b.append_value(0);
                                        }
                                    }
                                }
                            }
                            Arc::new(b.finish())
                        }
                        DataType::Float64 => {
                            let mut b = Float64Builder::new();
                            for raw in col {
                                if raw.trim().is_empty() {
                                    if is_nullable {
                                        b.append_null();
                                    } else {
                                        b.append_value(0.0);
                                    }
                                    continue;
                                }
                                match raw.parse::<f64>() {
                                    Ok(v) => b.append_value(v),
                                    Err(_) => {
                                        if is_nullable {
                                            b.append_null();
                                        } else {
                                            b.append_value(0.0);
                                        }
                                    }
                                }
                            }
                            Arc::new(b.finish())
                        }
                        DataType::Timestamp(_, _) => {
                            let mut b = TimestampMillisecondBuilder::new();
                            for raw in col {
                                if raw.trim().is_empty() {
                                    if is_nullable {
                                        b.append_null();
                                    } else {
                                        b.append_value(0);
                                    }
                                    continue;
                                }
                                match parse_timestamp_millis(raw) {
                                    Some(v) => b.append_value(v),
                                    None => {
                                        if is_nullable {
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
                            for raw in col {
                                if raw.trim().is_empty() && is_nullable {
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
