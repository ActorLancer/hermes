mod ingest;
pub mod readers;
pub mod traits;
pub mod writer;

pub use ingest::{
    CanonicalColumn, CanonicalTable, DetectedFormat, IngestionOutput, IngestionProfile,
    IngestionService,
};
pub use readers::{CsvReader, ExcelReader, JsonReader, NdjsonReader, ParquetReader, YamlReader};
pub use traits::{
    ColumnInfo, FormatReader, ParquetWriteResult, RecordBatchStream, ScalarKind, SchemaInference,
    StandardizedWriter, TableContext, canonicalize_name, columns_from_schema, infer_scalar_kind,
    kind_matches, promote_kind, scalar_kind_to_arrow,
};
pub use writer::InMemoryParquetWriter;
