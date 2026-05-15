use arrow::record_batch::RecordBatch;
use futures::StreamExt;
use parquet::arrow::ArrowWriter;
use sha2::{Digest, Sha256};

use crate::traits::{ParquetWriteResult, RecordBatchStream, StandardizedWriter, TableContext};

#[derive(Clone)]
pub struct InMemoryParquetWriter;

impl InMemoryParquetWriter {
    pub fn new() -> Self {
        Self
    }
}

impl Default for InMemoryParquetWriter {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait::async_trait]
impl StandardizedWriter for InMemoryParquetWriter {
    async fn write_parquet_batches(
        &self,
        _ctx: &TableContext,
        batches: RecordBatchStream,
    ) -> Result<Vec<ParquetWriteResult>, String> {
        let collected: Vec<RecordBatch> = batches
            .collect::<Vec<_>>()
            .await
            .into_iter()
            .filter_map(|r| match r {
                Ok(Some(b)) => Some(Ok(b)),
                Ok(None) => None,
                Err(e) => Some(Err(e)),
            })
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?;

        if collected.is_empty() {
            return Err("no record batches to write".to_string());
        }

        let schema = collected[0].schema();
        let merged = if collected.len() > 1 {
            arrow::compute::concat_batches(&schema, &collected).map_err(|e| e.to_string())?
        } else {
            collected.into_iter().next().unwrap()
        };

        let row_count = merged.num_rows();
        let column_count = merged.num_columns();

        let mut fp_hasher = Sha256::new();
        for field in merged.schema().fields() {
            fp_hasher.update(field.name().as_bytes());
            fp_hasher.update(format!("{:?}", field.data_type()).as_bytes());
        }
        let schema_fingerprint = hex::encode(fp_hasher.finalize());

        let mut buf = Vec::new();
        {
            let mut writer =
                ArrowWriter::try_new(&mut buf, merged.schema(), None).map_err(|e| e.to_string())?;
            writer.write(&merged).map_err(|e| e.to_string())?;
            writer.close().map_err(|e| e.to_string())?;
        }

        Ok(vec![ParquetWriteResult {
            row_count,
            column_count,
            parquet_bytes: buf.len() as u64,
            parquet_data: buf,
            schema_fingerprint,
        }])
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use arrow_array::{Int64Array, RecordBatch, StringArray};
    use arrow_schema::{DataType, Field, Schema};
    use futures::StreamExt;
    use futures::stream;

    use crate::traits::TableContext;

    use super::{InMemoryParquetWriter, StandardizedWriter};

    #[tokio::test]
    async fn writes_parquet_bytes_from_record_batch_stream() {
        let schema = Arc::new(Schema::new(vec![
            Field::new("id", DataType::Int64, false),
            Field::new("name", DataType::Utf8, true),
        ]));
        let batch = RecordBatch::try_new(
            schema,
            vec![
                Arc::new(Int64Array::from(vec![1, 2, 3])),
                Arc::new(StringArray::from(vec![Some("a"), Some("b"), None])),
            ],
        )
        .expect("batch");
        let stream = stream::iter(vec![Ok(Some(batch))]).boxed();

        let writer = InMemoryParquetWriter::new();
        let out = writer
            .write_parquet_batches(
                &TableContext {
                    asset_id: uuid::Uuid::now_v7(),
                    version_id: uuid::Uuid::now_v7(),
                    table_name: "users".to_string(),
                },
                stream,
            )
            .await
            .expect("write parquet");
        assert_eq!(out.len(), 1);
        assert!(out[0].parquet_bytes > 0);
        assert!(!out[0].parquet_data.is_empty());
        assert_eq!(out[0].row_count, 3);
    }
}
