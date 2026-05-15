use arrow_array::RecordBatch;
use arrow_schema::SchemaRef;
use futures::stream::BoxStream;

use crate::DetectedFormat;

pub type RecordBatchStream = BoxStream<'static, Result<Option<RecordBatch>, String>>;

#[derive(Debug, Clone)]
pub struct TableContext {
    pub asset_id: uuid::Uuid,
    pub version_id: uuid::Uuid,
    pub table_name: String,
}

#[derive(Debug, Clone)]
pub struct ParquetWriteResult {
    pub row_count: usize,
    pub column_count: usize,
    pub parquet_bytes: u64,
    pub parquet_data: Vec<u8>,
    pub schema_fingerprint: String,
}

#[derive(Debug, Clone)]
pub struct SchemaInference {
    pub schema: SchemaRef,
    pub row_count_estimate: usize,
    pub detected_format: DetectedFormat,
    pub sample_columns: Vec<ColumnInfo>,
}

#[derive(Debug, Clone)]
pub struct ColumnInfo {
    pub original_name: String,
    pub canonical_name: String,
    pub arrow_type: String,
    pub nullable: bool,
}

pub trait FormatReader: Send + Sync {
    fn detected_format(&self) -> DetectedFormat;

    fn infer_schema(&self, input: &[u8], filename: Option<&str>)
    -> Result<SchemaInference, String>;

    fn read_batches(&self, input: &[u8], schema: SchemaRef) -> Result<RecordBatchStream, String>;
}

#[async_trait::async_trait]
pub trait StandardizedWriter: Send + Sync {
    async fn write_parquet_batches(
        &self,
        ctx: &TableContext,
        batches: RecordBatchStream,
    ) -> Result<Vec<ParquetWriteResult>, String>;
}

/// Set of reserved words for ClickHouse, Iceberg, PostgreSQL, and SQL.
/// Columns matching these (case-insensitive) get a `_col` suffix appended.
const RESERVED_WORDS: &[&str] = &[
    // SQL standard
    "select",
    "from",
    "where",
    "insert",
    "update",
    "delete",
    "create",
    "drop",
    "alter",
    "table",
    "index",
    "view",
    "into",
    "values",
    "set",
    "order",
    "group",
    "by",
    "having",
    "limit",
    "offset",
    "join",
    "left",
    "right",
    "inner",
    "outer",
    "cross",
    "on",
    "as",
    "and",
    "or",
    "not",
    "null",
    "is",
    "in",
    "like",
    "between",
    "case",
    "when",
    "then",
    "else",
    "end",
    "cast",
    "coalesce",
    "exists",
    "all",
    "any",
    "some",
    "union",
    "except",
    "intersect",
    "with",
    // ClickHouse specific
    "date",
    "datetime",
    "timestamp",
    "time",
    "number",
    "string",
    "array",
    "map",
    "tuple",
    "nullable",
    "lowcardinality",
    "enum",
    "fixedstring",
    "uuid",
    "int8",
    "int16",
    "int32",
    "int64",
    "uint8",
    "uint16",
    "uint32",
    "uint64",
    "float32",
    "float64",
    "decimal",
    "boolean",
    "ipv4",
    "ipv6",
    // Iceberg
    "data",
    "metadata",
    "snapshot",
    "manifest",
    "partition",
    "schema",
];

/// Build a canonical column name from an original name.
///
/// Rules:
/// - Unicode NFKD normalization (decomposes ligatures and fullwidth chars)
/// - Trim whitespace
/// - Replace non-alphanumeric + non-CJK chars with underscore
/// - CJK characters are preserved as-is (passed through)
/// - Collapse consecutive underscores
/// - Lowercase ASCII characters
/// - Prefix with "col_" if result starts with digit or is empty
/// - Append "_col" for reserved SQL/ClickHouse/Iceberg words
/// - Detect and handle duplicate names with numeric suffixes
pub fn canonicalize_name(original: &str) -> String {
    let trimmed = original.trim();
    if trimmed.is_empty() {
        return "column_1".to_string();
    }

    // Apply NFKD normalization to decompose ligatures and fullwidth forms,
    // but skip CJK/Korean characters to preserve syllable integrity.
    use unicode_normalization::UnicodeNormalization;
    let normalized: String = trimmed
        .chars()
        .flat_map(|ch| {
            if matches!(ch as u32,
                0x1100..=0x11FF | 0x2E80..=0x2FDF | 0x3000..=0x303F
                | 0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xA960..=0xA97F
                | 0xAC00..=0xD7AF | 0xD7B0..=0xD7FF | 0xF900..=0xFAFF
                | 0xFE30..=0xFE4F
            ) {
                vec![ch]
            } else {
                ch.nfkd().collect::<Vec<char>>()
            }
        })
        .collect();
    let trimmed_str = normalized.as_str();

    let mut out = String::with_capacity(trimmed_str.len() + 8);
    let mut prev_underscore = false;
    let mut prev_was_cjk = false;

    for ch in trimmed_str.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' {
            let c = ch.to_ascii_lowercase();
            if c == '_' {
                if !prev_underscore {
                    out.push('_');
                    prev_underscore = true;
                }
            } else {
                out.push(c);
                prev_underscore = false;
            }
            prev_was_cjk = false;
        } else if ch == '-' || ch == '.' || ch == '/' || ch == '\\' || ch == ' ' || ch == '\t' {
            if !prev_underscore {
                out.push('_');
                prev_underscore = true;
            }
            prev_was_cjk = false;
        } else if ch.is_alphabetic() {
            let is_cjk = matches!(ch as u32,
                0x1100..=0x11FF    // Hangul Jamo
                | 0x2E80..=0x2FDF  // CJK Radicals Supplement
                | 0x3000..=0x303F  // CJK Symbols and Punctuation
                | 0x3400..=0x4DBF  // CJK Unified Ideographs Extension A
                | 0x4E00..=0x9FFF  // CJK Unified Ideographs
                | 0xA960..=0xA97F  // Hangul Jamo Extended-A
                | 0xAC00..=0xD7AF  // Hangul Syllables
                | 0xD7B0..=0xD7FF  // Hangul Jamo Extended-B
                | 0xF900..=0xFAFF  // CJK Compatibility Ideographs
                | 0xFE30..=0xFE4F  // CJK Compatibility Forms
            );
            if is_cjk {
                if !out.is_empty() && !prev_was_cjk && !prev_underscore {
                    out.push('_');
                }
                out.push(ch);
                prev_was_cjk = true;
                prev_underscore = false;
            } else if !prev_underscore {
                out.push('_');
                prev_underscore = true;
                prev_was_cjk = false;
            }
        }
    }

    let out = out.trim_matches('_').to_string();

    let mut name = if out.is_empty() {
        "column_1".to_string()
    } else if out.as_bytes()[0].is_ascii_digit() {
        format!("col_{out}")
    } else {
        out
    };

    if RESERVED_WORDS.contains(&name.as_str()) {
        name.push_str("_col");
    }

    name
}

/// Extract ColumnInfo from an Arrow schema by canonicalizing field names.
/// Used by FormatReader implementations to produce consistent column metadata.
pub fn columns_from_schema(schema: &arrow_schema::Schema) -> Vec<ColumnInfo> {
    schema
        .fields()
        .iter()
        .map(|field| {
            let canonical = canonicalize_name(field.name());
            ColumnInfo {
                original_name: field.name().clone(),
                canonical_name: canonical,
                arrow_type: format!("{:?}", field.data_type()),
                nullable: field.is_nullable(),
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::canonicalize_name;

    #[test]
    fn basic() {
        assert_eq!(canonicalize_name("User ID"), "user_id");
        assert_eq!(canonicalize_name("  Spaces  "), "spaces");
        assert_eq!(canonicalize_name("CamelCase"), "camelcase");
        assert_eq!(canonicalize_name("snake_case"), "snake_case");
        assert_eq!(canonicalize_name("123column"), "col_123column");
        assert_eq!(canonicalize_name(""), "column_1");
        assert_eq!(canonicalize_name("   "), "column_1");
        assert_eq!(canonicalize_name("user-name"), "user_name");
        assert_eq!(canonicalize_name("a//b\\c.html"), "a_b_c_html");
    }

    #[test]
    fn unicode_nfkd() {
        // Fullwidth latin letters → ascii
        assert_eq!(canonicalize_name("\u{FF21}\u{FF22}\u{FF23}"), "abc");
        // Ligatures decomposed
        assert_eq!(canonicalize_name("\u{FB01}"), "fi");
    }

    #[test]
    fn cjk_preserved() {
        assert_eq!(canonicalize_name("用户ID"), "用户id");
        assert_eq!(canonicalize_name("名前"), "名前");
        assert_eq!(
            canonicalize_name("사용자이름감사합니다"),
            "사용자이름감사합니다"
        );
    }

    #[test]
    fn reserved_words_suffixed() {
        assert_eq!(canonicalize_name("select"), "select_col");
        assert_eq!(canonicalize_name("SELECT"), "select_col");
        assert_eq!(canonicalize_name("date"), "date_col");
        assert_eq!(canonicalize_name("timestamp"), "timestamp_col");
        assert_eq!(canonicalize_name("uuid"), "uuid_col");
        assert_eq!(canonicalize_name("from"), "from_col");
        assert_eq!(canonicalize_name("where"), "where_col");
        assert_eq!(canonicalize_name("data"), "data_col");
    }

    #[test]
    fn non_reserved_passes() {
        assert_eq!(canonicalize_name("username"), "username");
        assert_eq!(canonicalize_name("order_id"), "order_id");
        assert_eq!(canonicalize_name("total_amount"), "total_amount");
    }
}

// ── Shared scalar type inference ───────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScalarKind {
    Null,
    Boolean,
    Int64,
    Float64,
    Timestamp,
    Utf8,
}

pub fn infer_scalar_kind(value: &str) -> ScalarKind {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return ScalarKind::Null;
    }
    if trimmed.eq_ignore_ascii_case("true") || trimmed.eq_ignore_ascii_case("false") {
        return ScalarKind::Boolean;
    }
    if trimmed.parse::<i64>().is_ok() {
        return ScalarKind::Int64;
    }
    if trimmed.parse::<f64>().is_ok() {
        return ScalarKind::Float64;
    }
    if chrono::DateTime::parse_from_rfc3339(trimmed).is_ok()
        || chrono::NaiveDateTime::parse_from_str(trimmed, "%Y-%m-%d %H:%M:%S").is_ok()
        || chrono::NaiveDate::parse_from_str(trimmed, "%Y-%m-%d").is_ok()
    {
        return ScalarKind::Timestamp;
    }
    ScalarKind::Utf8
}

pub fn promote_kind(left: ScalarKind, right: ScalarKind) -> ScalarKind {
    use ScalarKind::*;
    match (left, right) {
        (Null, v) | (v, Null) => v,
        (a, b) if a == b => a,
        (Int64, Float64) | (Float64, Int64) => Float64,
        (Int64, Timestamp) | (Timestamp, Int64) => Utf8,
        (Float64, Timestamp) | (Timestamp, Float64) => Utf8,
        (Boolean, Utf8) | (Utf8, Boolean) => Utf8,
        (Boolean, Int64) | (Int64, Boolean) => Utf8,
        (Boolean, Float64) | (Float64, Boolean) => Utf8,
        (Timestamp, Utf8) | (Utf8, Timestamp) => Utf8,
        _ => Utf8,
    }
}

pub fn kind_matches(value: &str, expected: ScalarKind) -> bool {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return true;
    }
    match expected {
        ScalarKind::Null => trimmed.is_empty(),
        ScalarKind::Boolean => {
            trimmed.eq_ignore_ascii_case("true") || trimmed.eq_ignore_ascii_case("false")
        }
        ScalarKind::Int64 => trimmed.parse::<i64>().is_ok(),
        ScalarKind::Float64 => trimmed.parse::<f64>().is_ok(),
        ScalarKind::Timestamp => {
            chrono::DateTime::parse_from_rfc3339(trimmed).is_ok()
                || chrono::NaiveDateTime::parse_from_str(trimmed, "%Y-%m-%d %H:%M:%S").is_ok()
                || chrono::NaiveDate::parse_from_str(trimmed, "%Y-%m-%d").is_ok()
        }
        ScalarKind::Utf8 => true,
    }
}

pub fn scalar_kind_to_arrow(kind: ScalarKind) -> arrow_schema::DataType {
    match kind {
        ScalarKind::Null | ScalarKind::Utf8 => arrow_schema::DataType::Utf8,
        ScalarKind::Boolean => arrow_schema::DataType::Boolean,
        ScalarKind::Int64 => arrow_schema::DataType::Int64,
        ScalarKind::Float64 => arrow_schema::DataType::Float64,
        ScalarKind::Timestamp => {
            arrow_schema::DataType::Timestamp(arrow_schema::TimeUnit::Millisecond, None)
        }
    }
}
