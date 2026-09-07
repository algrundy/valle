//! Batches finished WARC records into Parquet row groups and flushes them
//! to object storage.
//!
//! This is what actually answers the MinIO 5MB-per-part floor: instead of
//! one object per captured document (most of which are far under 5MB),
//! many captures accumulate as rows — WARC record bytes in a `BINARY`
//! column, plus columns mirroring the WARC header fields so a query can
//! filter by url/status/time without touching payload — and flush together
//! as one appropriately-sized Parquet file. The buffering that happens
//! here is the batch buffer, not a per-document one; `capture.rs` already
//! finished with its (much smaller, per-document) buffer before a row ever
//! reaches this file.
//!
//! VERIFY AGAINST THE PINNED `parquet`/`arrow-*` VERSIONS: the
//! `AsyncArrowWriter` + `object_store::buffered::BufWriter` pairing below
//! is the current documented pattern for writing Arrow batches straight to
//! an object store without a local temp file, but exact builder-prop and
//! writer-option names shift across arrow-rs releases — check
//! `parquet::arrow::async_writer` docs for the pinned version before
//! assuming every call here compiles as-is.

use std::sync::Arc;

use arrow_array::builder::BinaryBuilder;
use arrow_array::{ArrayRef, RecordBatch, StringArray, TimestampMillisecondArray, UInt16Array};
use arrow_schema::{DataType, Field, Schema, TimeUnit};
use object_store::{ObjectStore, path::Path as ObjectPath};
use parquet::arrow::async_writer::AsyncArrowWriter;

use crate::capture::AssembledCapture;
use crate::error::VnetError;

fn schema() -> Arc<Schema> {
    Arc::new(Schema::new(vec![
        Field::new("capture_id", DataType::Utf8, false),
        Field::new("target_uri", DataType::Utf8, false),
        Field::new(
            "fetched_at",
            DataType::Timestamp(TimeUnit::Millisecond, None),
            false,
        ),
        Field::new("status_code", DataType::UInt16, false),
        Field::new("content_digest_blake3", DataType::Utf8, false),
        Field::new("warc_record", DataType::Binary, false),
    ]))
}

/// One assembled capture, reduced to exactly what a Parquet row needs. Built
/// by the pipeline once `warc_record::build_response_record` has already
/// produced the record bytes, so this file never has to know how a WARC
/// record is framed — only that it's a blob to store.
pub struct CaptureRow {
    pub capture_id: String,
    pub target_uri: String,
    pub fetched_at_unix_ms: i64,
    pub status_code: u16,
    pub content_digest_blake3: String,
    pub warc_record: Vec<u8>,
}

impl CaptureRow {
    pub fn from_capture(capture: &AssembledCapture, warc_record: Vec<u8>) -> Self {
        Self {
            capture_id: capture.metadata.capture_id.clone(),
            target_uri: capture.metadata.target_uri.clone(),
            fetched_at_unix_ms: capture.metadata.fetched_at.timestamp_millis(),
            status_code: capture.metadata.status_code,
            content_digest_blake3: blake3::hash(&capture.body).to_hex().to_string(),
            warc_record,
        }
    }
}

/// Accumulates `CaptureRow`s in memory (Arrow column builders — cheap,
/// contiguous, nothing per-row heap-allocated beyond the binary payloads
/// themselves) and flushes a Parquet file to object storage once a
/// threshold is hit. Call `flush` on a timer too (see `pipeline.rs`) so a
/// slow trickle of captures doesn't sit unflushed indefinitely.
pub struct RowBatchWriter {
    store: Arc<dyn ObjectStore>,
    prefix: String,
    max_rows: usize,
    max_pending_bytes: usize,
    pending_bytes: usize,
    capture_ids: Vec<String>,
    target_uris: Vec<String>,
    fetched_ats: Vec<i64>,
    status_codes: Vec<u16>,
    digests: Vec<String>,
    warc_records: Vec<Vec<u8>>,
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
            capture_ids: Vec::new(),
            target_uris: Vec::new(),
            fetched_ats: Vec::new(),
            status_codes: Vec::new(),
            digests: Vec::new(),
            warc_records: Vec::new(),
        }
    }

    /// Adds one row to the pending batch. Returns `true` if a threshold was
    /// crossed and the caller should call `flush` now.
    pub fn push(&mut self, row: CaptureRow) -> bool {
        self.pending_bytes += row.warc_record.len();
        self.capture_ids.push(row.capture_id);
        self.target_uris.push(row.target_uri);
        self.fetched_ats.push(row.fetched_at_unix_ms);
        self.status_codes.push(row.status_code);
        self.digests.push(row.content_digest_blake3);
        self.warc_records.push(row.warc_record);

        self.capture_ids.len() >= self.max_rows || self.pending_bytes >= self.max_pending_bytes
    }

    pub fn pending_rows(&self) -> usize {
        self.capture_ids.len()
    }

    /// Writes everything pending as one Parquet file and clears the batch.
    /// A no-op (no object written) when nothing is pending, so a timer-driven
    /// flush during a quiet period doesn't produce empty files.
    pub async fn flush(&mut self) -> Result<(), VnetError> {
        if self.capture_ids.is_empty() {
            return Ok(());
        }

        let batch = self.build_record_batch()?;
        let object_path = ObjectPath::from(format!(
            "{}/{}.parquet",
            self.prefix.trim_end_matches('/'),
            uuid::Uuid::now_v7()
        ));

        // `BufWriter` handles the multipart dance itself (buffers until it
        // has a part that clears the 5MB floor, then uploads it), which is
        // the whole point of routing every capture through this batch
        // writer rather than trying to PUT each one individually.
        let writer = object_store::buffered::BufWriter::new(Arc::clone(&self.store), object_path);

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

        self.clear();
        Ok(())
    }

    fn build_record_batch(&self) -> Result<RecordBatch, VnetError> {
        let mut warc_builder = BinaryBuilder::new();
        for record in &self.warc_records {
            warc_builder.append_value(record);
        }

        let columns: Vec<ArrayRef> = vec![
            Arc::new(StringArray::from(self.capture_ids.clone())),
            Arc::new(StringArray::from(self.target_uris.clone())),
            Arc::new(TimestampMillisecondArray::from(self.fetched_ats.clone())),
            Arc::new(UInt16Array::from(self.status_codes.clone())),
            Arc::new(StringArray::from(self.digests.clone())),
            Arc::new(warc_builder.finish()),
        ];

        RecordBatch::try_new(schema(), columns)
            .map_err(|error| VnetError::BatchWrite(error.to_string()))
    }

    fn clear(&mut self) {
        self.pending_bytes = 0;
        self.capture_ids.clear();
        self.target_uris.clear();
        self.fetched_ats.clear();
        self.status_codes.clear();
        self.digests.clear();
        self.warc_records.clear();
    }
}
