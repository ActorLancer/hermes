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
    ColumnInfo, FormatReader, InMemoryParquetWriter, ParquetWriteResult, RecordBatchStream,
    SchemaInference, StandardizedWriter, TableContext, canonicalize_name, columns_from_schema,
};
pub use writer::InMemoryParquetWriter as ParquetWriter;
