use std::sync::Arc;

use arrow::array::{
    Array, BooleanBuilder, Float64Builder, Int64Builder, StringBuilder, TimestampMillisecondBuilder,
};
use arrow::record_batch::RecordBatch;
use arrow_schema::{DataType, Field, Schema, SchemaRef};
use calamine::{Data, DataType as CalDataType, Reader, open_workbook_auto_from_rs};
use futures::{StreamExt, stream};

use crate::{
    DetectedFormat,
    traits::{
        ColumnInfo, FormatReader, RecordBatchStream, ScalarKind, SchemaInference,
        infer_scalar_kind, promote_kind, scalar_kind_to_arrow,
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
    for fmt in [
        "%Y-%m-%d %H:%M:%S",
        "%Y-%m-%d %H:%M",
        "%Y/%m/%d %H:%M:%S",
        "%Y/%m/%d %H:%M",
        "%Y-%m-%dT%H:%M:%S",
        "%Y-%m-%dT%H:%M:%S%.f",
    ] {
        if let Ok(dt) = chrono::NaiveDateTime::parse_from_str(raw, fmt) {
            return Some(dt.and_utc().timestamp_millis());
        }
    }
    for fmt in ["%Y-%m-%d", "%Y/%m/%d"] {
        if let Ok(d) = chrono::NaiveDate::parse_from_str(raw, fmt)
            && let Some(dt) = d.and_hms_opt(0, 0, 0)
        {
            return Some(dt.and_utc().timestamp_millis());
        }
    }
    None
}

fn is_null_cell(cell: &Data) -> bool {
    match cell {
        Data::Empty => true,
        Data::String(s) | Data::DateTimeIso(s) | Data::DurationIso(s) => s.trim().is_empty(),
        _ => false,
    }
}

fn parse_bool_str(raw: &str) -> Option<bool> {
    let v = raw.trim();
    if v.is_empty() {
        return None;
    }
    if v.eq_ignore_ascii_case("true")
        || v.eq_ignore_ascii_case("t")
        || v.eq_ignore_ascii_case("yes")
        || v.eq_ignore_ascii_case("y")
        || v.eq_ignore_ascii_case("on")
        || v == "1"
    {
        return Some(true);
    }
    if v.eq_ignore_ascii_case("false")
        || v.eq_ignore_ascii_case("f")
        || v.eq_ignore_ascii_case("no")
        || v.eq_ignore_ascii_case("n")
        || v.eq_ignore_ascii_case("off")
        || v == "0"
    {
        return Some(false);
    }
    None
}

fn parse_i64_cell(cell: &Data) -> Option<i64> {
    match cell {
        Data::Int(v) => Some(*v),
        Data::Float(v) => {
            if v.is_finite() && v.fract() == 0.0 && *v >= i64::MIN as f64 && *v <= i64::MAX as f64 {
                Some(*v as i64)
            } else {
                None
            }
        }
        Data::Bool(v) => Some(if *v { 1 } else { 0 }),
        Data::String(v) => {
            let t = v.trim();
            if t.is_empty() {
                None
            } else if let Ok(parsed) = t.parse::<i64>() {
                Some(parsed)
            } else if let Ok(parsed) = t.parse::<f64>() {
                if parsed.is_finite()
                    && parsed.fract() == 0.0
                    && parsed >= i64::MIN as f64
                    && parsed <= i64::MAX as f64
                {
                    Some(parsed as i64)
                } else {
                    None
                }
            } else {
                None
            }
        }
        _ => None,
    }
}

fn parse_f64_cell(cell: &Data) -> Option<f64> {
    match cell {
        Data::Float(v) => Some(*v),
        Data::Int(v) => Some(*v as f64),
        Data::Bool(v) => Some(if *v { 1.0 } else { 0.0 }),
        Data::String(v) => v.trim().parse::<f64>().ok(),
        _ => None,
    }
}

fn parse_bool_cell(cell: &Data) -> Option<bool> {
    match cell {
        Data::Bool(v) => Some(*v),
        Data::Int(v) => match *v {
            0 => Some(false),
            1 => Some(true),
            _ => None,
        },
        Data::Float(v) => {
            if *v == 0.0 {
                Some(false)
            } else if *v == 1.0 {
                Some(true)
            } else {
                None
            }
        }
        Data::String(v) => parse_bool_str(v),
        _ => None,
    }
}

fn parse_timestamp_millis_cell(cell: &Data) -> Option<i64> {
    if let Some(dt) = cell.as_datetime() {
        return Some(dt.and_utc().timestamp_millis());
    }
    match cell {
        Data::DateTimeIso(v) | Data::String(v) => parse_timestamp_millis(v),
        _ => None,
    }
}

fn infer_scalar_kind_cell(cell: Option<&Data>) -> ScalarKind {
    let Some(cell) = cell else {
        return ScalarKind::Null;
    };
    match cell {
        Data::Empty => ScalarKind::Null,
        Data::Bool(_) => ScalarKind::Boolean,
        Data::Int(_) => ScalarKind::Int64,
        Data::Float(_) => ScalarKind::Float64,
        Data::DateTime(_) | Data::DateTimeIso(_) => ScalarKind::Timestamp,
        Data::DurationIso(_) => ScalarKind::Utf8,
        Data::String(v) => infer_scalar_kind(v),
        Data::Error(_) => ScalarKind::Utf8,
    }
}

fn kind_matches_cell(cell: Option<&Data>, expected: ScalarKind) -> bool {
    let Some(cell) = cell else {
        return true;
    };
    if is_null_cell(cell) {
        return true;
    }
    match expected {
        ScalarKind::Null => is_null_cell(cell),
        ScalarKind::Boolean => parse_bool_cell(cell).is_some(),
        ScalarKind::Int64 => parse_i64_cell(cell).is_some(),
        ScalarKind::Float64 => parse_f64_cell(cell).is_some(),
        ScalarKind::Timestamp => parse_timestamp_millis_cell(cell).is_some(),
        ScalarKind::Utf8 => true,
    }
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
        let sample_limit = self.sample_rows_per_sheet.clamp(1, 5_000);

        for row in rows_iter.clone().take(sample_limit) {
            for idx in 0..headers.len() {
                let detected = infer_scalar_kind_cell(row.get(idx));
                if detected == ScalarKind::Null {
                    nullable[idx] = true;
                }
                kinds[idx] = promote_kind(kinds[idx], detected);
            }
        }

        for row in rows_iter {
            for idx in 0..headers.len() {
                let cell = row.get(idx);
                if infer_scalar_kind_cell(cell) == ScalarKind::Null {
                    nullable[idx] = true;
                    continue;
                }
                if let Some(v) = cell
                    && !kind_matches_cell(Some(v), kinds[idx])
                {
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

                let mut values: Vec<Vec<Data>> = vec![Vec::new(); header_count];
                for row in rows_iter {
                    for (idx, bucket) in values.iter_mut().enumerate().take(header_count) {
                        let v = row.get(idx).cloned().unwrap_or_default();
                        bucket.push(v);
                    }
                }

                let mut arrays: Vec<Arc<dyn Array>> = Vec::with_capacity(header_count);
                for (idx, col) in values.iter().enumerate().take(header_count) {
                    let field = sch.field(idx);
                    let is_nullable = field.is_nullable();
                    let dt = field.data_type();

                    let array: Arc<dyn Array> = match dt {
                        DataType::Boolean => {
                            let mut b = BooleanBuilder::new();
                            for cell in col {
                                if is_null_cell(cell) {
                                    if is_nullable {
                                        b.append_null();
                                    } else {
                                        b.append_value(false);
                                    }
                                    continue;
                                }
                                match parse_bool_cell(cell) {
                                    Some(v) => b.append_value(v),
                                    None => {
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
                            for cell in col {
                                if is_null_cell(cell) {
                                    if is_nullable {
                                        b.append_null();
                                    } else {
                                        b.append_value(0);
                                    }
                                    continue;
                                }
                                match parse_i64_cell(cell) {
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
                        DataType::Float64 => {
                            let mut b = Float64Builder::new();
                            for cell in col {
                                if is_null_cell(cell) {
                                    if is_nullable {
                                        b.append_null();
                                    } else {
                                        b.append_value(0.0);
                                    }
                                    continue;
                                }
                                match parse_f64_cell(cell) {
                                    Some(v) => b.append_value(v),
                                    None => {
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
                            for cell in col {
                                if is_null_cell(cell) {
                                    if is_nullable {
                                        b.append_null();
                                    } else {
                                        b.append_value(0);
                                    }
                                    continue;
                                }
                                match parse_timestamp_millis_cell(cell) {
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
                            for cell in col {
                                if is_null_cell(cell) && is_nullable {
                                    b.append_null();
                                } else {
                                    let raw = cell.to_string();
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

#[cfg(test)]
mod tests {
    use calamine::{Data, ExcelDateTime, ExcelDateTimeType};

    use super::{
        ScalarKind, infer_scalar_kind_cell, kind_matches_cell, parse_bool_cell, parse_i64_cell,
        parse_timestamp_millis_cell,
    };

    #[test]
    fn parse_bool_cell_accepts_common_representations() {
        assert_eq!(
            parse_bool_cell(&Data::String("TRUE".to_string())),
            Some(true)
        );
        assert_eq!(
            parse_bool_cell(&Data::String("No".to_string())),
            Some(false)
        );
        assert_eq!(parse_bool_cell(&Data::String("1".to_string())), Some(true));
        assert_eq!(parse_bool_cell(&Data::Int(0)), Some(false));
    }

    #[test]
    fn parse_i64_cell_accepts_integral_float_and_bool() {
        assert_eq!(parse_i64_cell(&Data::Float(42.0)), Some(42));
        assert_eq!(parse_i64_cell(&Data::String("7.0".to_string())), Some(7));
        assert_eq!(parse_i64_cell(&Data::Bool(true)), Some(1));
        assert_eq!(parse_i64_cell(&Data::Float(1.5)), None);
    }

    #[test]
    fn parse_timestamp_cell_covers_excel_datetime_and_iso() {
        let dt = Data::DateTime(ExcelDateTime::new(
            45292.5,
            ExcelDateTimeType::DateTime,
            false,
        ));
        assert!(parse_timestamp_millis_cell(&dt).is_some());
        assert!(
            parse_timestamp_millis_cell(&Data::DateTimeIso("2025-01-02T03:04:05".to_string()))
                .is_some()
        );
        assert!(parse_timestamp_millis_cell(&Data::String("2025/01/02".to_string())).is_some());
    }

    #[test]
    fn infer_and_match_respect_excel_native_types() {
        let dt = Data::DateTime(ExcelDateTime::new(
            45292.5,
            ExcelDateTimeType::DateTime,
            false,
        ));
        assert_eq!(infer_scalar_kind_cell(Some(&dt)), ScalarKind::Timestamp);
        assert!(kind_matches_cell(
            Some(&Data::String("YES".to_string())),
            ScalarKind::Boolean
        ));
        assert!(kind_matches_cell(
            Some(&Data::Float(3.0)),
            ScalarKind::Int64
        ));
    }
}
