//! Capture-ID lookup index: `<index_prefix>/<capture_id>.json`, create-only.
//!
//! The index is authoritative for "which Parquet row is capture X". It is
//! written after the Parquet file commits and before a receipt is emitted.
//! A crash between the two leaves an unindexed (orphan) Parquet row; the
//! redelivered reference is committed again and indexed, so lookups always
//! resolve to exactly one logical capture.
use std::sync::Arc;

use chrono::{DateTime, Utc};
use object_store::{ObjectStore, ObjectStoreExt, PutMode, PutOptions, path::Path as ObjectPath};
use serde::{Deserialize, Serialize};
use vcapture::capture::{
    CAPTURE_RECEIPT_SCHEMA_VERSION, CaptureReceipt, CaptureRef, ParquetLocation,
};

use crate::error::VnetError;

pub const EVIDENCE_STORE: &str = "evidence";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IndexEntry {
    pub schema_version: u32,
    pub capture_id: String,
    pub fetch_key: String,
    pub job_id: String,
    pub attempt_id: String,
    pub namespace: String,
    pub payload_sha256: String,
    pub payload_bytes: u64,
    pub warc_record_id: String,
    pub warc_record_sha256: String,
    pub warc_record_bytes: u64,
    pub parquet: ParquetLocation,
    pub committed_at: DateTime<Utc>,
}

impl IndexEntry {
    pub fn same_bytes(&self, capture: &CaptureRef) -> bool {
        self.payload_sha256 == capture.body.sha256 && self.payload_bytes == capture.body.size
    }

    pub fn receipt(&self, index_key: &str) -> CaptureReceipt {
        CaptureReceipt {
            schema_version: CAPTURE_RECEIPT_SCHEMA_VERSION,
            capture_id: self.capture_id.clone(),
            fetch_key: self.fetch_key.clone(),
            job_id: self.job_id.clone(),
            attempt_id: self.attempt_id.clone(),
            namespace: self.namespace.clone(),
            warc_record_id: self.warc_record_id.clone(),
            payload_sha256: self.payload_sha256.clone(),
            payload_bytes: self.payload_bytes,
            warc_record_sha256: self.warc_record_sha256.clone(),
            warc_record_bytes: self.warc_record_bytes,
            parquet: self.parquet.clone(),
            index_key: index_key.to_owned(),
            committed_at: self.committed_at,
        }
    }
}

pub enum IndexCommit {
    Created,
    Existing(Box<IndexEntry>),
}

#[derive(Clone)]
pub struct CaptureIndex {
    store: Arc<dyn ObjectStore>,
    prefix: String,
}

impl CaptureIndex {
    pub fn new(store: Arc<dyn ObjectStore>, prefix: &str) -> Self {
        Self {
            store,
            prefix: prefix.trim_matches('/').to_owned(),
        }
    }

    pub fn key(&self, capture_id: &str) -> String {
        format!("{}/{capture_id}.json", self.prefix)
    }

    pub async fn get(&self, capture_id: &str) -> Result<Option<IndexEntry>, VnetError> {
        match self
            .store
            .get(&ObjectPath::from(self.key(capture_id)))
            .await
        {
            Ok(result) => {
                let bytes = result
                    .bytes()
                    .await
                    .map_err(|e| VnetError::ObjectStore(e.to_string()))?;
                let entry: IndexEntry = serde_json::from_slice(&bytes)
                    .map_err(|e| VnetError::ObjectStore(format!("corrupt index entry: {e}")))?;
                Ok(Some(entry))
            }
            Err(object_store::Error::NotFound { .. }) => Ok(None),
            Err(error) => Err(VnetError::ObjectStore(error.to_string())),
        }
    }

    pub async fn create(&self, entry: &IndexEntry) -> Result<IndexCommit, VnetError> {
        let bytes = serde_json::to_vec(entry).map_err(|e| VnetError::ObjectStore(e.to_string()))?;
        let options = PutOptions {
            mode: PutMode::Create,
            ..Default::default()
        };
        match self
            .store
            .put_opts(
                &ObjectPath::from(self.key(&entry.capture_id)),
                bytes.into(),
                options,
            )
            .await
        {
            Ok(_) => Ok(IndexCommit::Created),
            Err(object_store::Error::AlreadyExists { .. }) => {
                let existing = self
                    .get(&entry.capture_id)
                    .await?
                    .ok_or_else(|| VnetError::ObjectStore("index entry vanished".into()))?;
                Ok(IndexCommit::Existing(Box::new(existing)))
            }
            Err(error) => Err(VnetError::ObjectStore(error.to_string())),
        }
    }
}
