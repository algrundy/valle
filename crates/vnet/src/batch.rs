//! Batches committed WARC records into Parquet files in the evidence store.
//!
//! Many captures accumulate as rows — WARC record bytes in a `BINARY` column,
//! plus columns mirroring the WARC/capture fields so a query can filter by
//! URL/status/time without touching payload — and flush as one Parquet file.
//! A flush returns the object key; row positions are the push order, which is
//! what the capture-ID index and receipts point at.

use std::sync::Arc;

use arrow_array::builder::BinaryBuilder;
use arrow_array::{
    ArrayRef, RecordBatch, StringArray, TimestampMillisecondArray, UInt16Array, UInt64Array,
};
use arrow_schema::{DataType, Field, Schema, TimeUnit};
use object_store::{ObjectStore, path::Path as ObjectPath};
use parquet::arrow::async_writer::AsyncArrowWriter;
use vcapture::capture::CaptureRef;

use crate::error::VnetError;

fn schema() -> Arc<Schema> {
    Arc::new(Schema::new(vec![
        Field::new("capture_id", DataType::Utf8, false),
        Field::new("fetch_key", DataType::Utf8, false),
        Field::new("job_id", DataType::Utf8, false),
        Field::new("attempt_id", DataType::Utf8, false),
        Field::new("namespace", DataType::Utf8, false),
        Field::new("target_uri", DataType::Utf8, false),
        Field::new(
            "fetched_at",
            DataType::Timestamp(TimeUnit::Millisecond, None),
            false,
        ),
        Field::new("status_code", DataType::UInt16, false),
        Field::new("content_type", DataType::Utf8, true),
        Field::new("payload_sha256", DataType::Utf8, false),
        Field::new("payload_bytes", DataType::UInt64, false),
        Field::new("warc_record_id", DataType::Utf8, false),
        Field::new("warc_record", DataType::Binary, false),
        Field::new("capture_ref", DataType::Utf8, false),
    ]))
}

pub struct CaptureRow {
    pub capture: CaptureRef,
    pub warc_record_id: String,
    pub warc_record: Vec<u8>,
}

pub struct RowBatchWriter {
    store: Arc<dyn ObjectStore>,
    prefix: String,
    max_rows: usize,
    max_pending_bytes: usize,
    pending_bytes: usize,
    rows: Vec<CaptureRow>,
}

impl RowBatchWriter {
    pub fn new(
        store: Arc<dyn ObjectStore>,
        prefix: impl Into<String>,
        max_rows: usize,
        max_pending_bytes: usize,
    ) -> Self {
        Self {
            store,
            prefix: prefix.into(),
            max_rows,
            max_pending_bytes,
            pending_bytes: 0,
            rows: Vec::new(),
        }
    }

    /// Adds one row and returns its position in the next flushed file.
    pub fn push(&mut self, row: CaptureRow) -> u64 {
        self.pending_bytes += row.warc_record.len();
        self.rows.push(row);
        (self.rows.len() - 1) as u64
    }

    pub fn is_full(&self) -> bool {
        self.rows.len() >= self.max_rows || self.pending_bytes >= self.max_pending_bytes
    }

    pub fn pending_rows(&self) -> usize {
        self.rows.len()
    }

    pub fn pending_bytes(&self) -> usize {
        self.pending_bytes
    }

    /// Writes everything pending as one Parquet file and returns its key.
    /// The batch is only cleared on success, so a failed flush can be retried.
    pub async fn flush(&mut self) -> Result<Option<String>, VnetError> {
        if self.rows.is_empty() {
            return Ok(None);
        }
        let batch = self.build_record_batch()?;
        let key = format!(
            "{}/{}/{}.parquet",
            self.prefix.trim_end_matches('/'),
            chrono::Utc::now().format("%Y/%m/%d"),
            uuid::Uuid::now_v7()
        );
        // `BufWriter` handles multipart upload once a part clears the 5MB floor.
        let writer = object_store::buffered::BufWriter::new(
            Arc::clone(&self.store),
            ObjectPath::from(key.as_str()),
        );
        let mut arrow_writer = AsyncArrowWriter::try_new(writer, batch.schema(), None)
            .map_err(|error| VnetError::BatchWrite(error.to_string()))?;
        arrow_writer
            .write(&batch)
            .await
            .map_err(|error| VnetError::BatchWrite(error.to_string()))?;
        arrow_writer
            .close()
            .await
            .map_err(|error| VnetError::BatchWrite(error.to_string()))?;
        self.rows.clear();
        self.pending_bytes = 0;
        Ok(Some(key))
    }

    fn build_record_batch(&self) -> Result<RecordBatch, VnetError> {
        let text = |f: fn(&CaptureRow) -> String| -> ArrayRef {
            Arc::new(StringArray::from(
                self.rows.iter().map(f).collect::<Vec<_>>(),
            ))
        };
        let mut warc_builder = BinaryBuilder::new();
        for row in &self.rows {
            warc_builder.append_value(&row.warc_record);
        }
        let refs = self
            .rows
            .iter()
            .map(|row| serde_json::to_string(&row.capture))
            .collect::<Result<Vec<_>, _>>()
            .map_err(|error| VnetError::BatchWrite(error.to_string()))?;
        let columns: Vec<ArrayRef> = vec![
            text(|r| r.capture.capture_id.clone()),
            text(|r| r.capture.fetch_key.clone()),
            text(|r| r.capture.job_id.clone()),
            text(|r| r.capture.attempt_id.clone()),
            text(|r| r.capture.namespace.clone()),
            text(|r| r.capture.effective_url.clone()),
            Arc::new(TimestampMillisecondArray::from(
                self.rows
                    .iter()
                    .map(|r| r.capture.fetched_at.timestamp_millis())
                    .collect::<Vec<_>>(),
            )),
            Arc::new(UInt16Array::from(
                self.rows
                    .iter()
                    .map(|r| r.capture.status)
                    .collect::<Vec<_>>(),
            )),
            Arc::new(StringArray::from(
                self.rows
                    .iter()
                    .map(|r| r.capture.content_type.clone())
                    .collect::<Vec<_>>(),
            )),
            text(|r| r.capture.body.sha256.clone()),
            Arc::new(UInt64Array::from(
                self.rows
                    .iter()
                    .map(|r| r.capture.body.size)
                    .collect::<Vec<_>>(),
            )),
            text(|r| r.warc_record_id.clone()),
            Arc::new(warc_builder.finish()),
            Arc::new(StringArray::from(refs)),
        ];
        RecordBatch::try_new(schema(), columns)
            .map_err(|error| VnetError::BatchWrite(error.to_string()))
    }
}
