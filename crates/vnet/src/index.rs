//! Capture-ID lookup index: `<index_prefix>/<capture_id>.json`, create-only.
//!
//! The index is authoritative for "which Parquet row is capture X". It is
//! written after the Parquet file commits and before a receipt is emitted.
//! A crash between the two leaves an unindexed (orphan) Parquet row; the
//! redelivered reference is committed again and indexed, so lookups always
//! resolve to exactly one logical capture.
use std::sync::Arc;

use object_store::{ObjectStore, ObjectStoreExt, PutMode, PutOptions, path::Path as ObjectPath};


use crate::error::VnetError;

pub const EVIDENCE_STORE: &str = "evidence";

pub use vcapture::capture::IndexEntry;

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
