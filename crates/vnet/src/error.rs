use thiserror::Error;

#[derive(Debug, Error)]
pub enum VnetError {
    #[error("invalid capture metadata: {0}")]
    InvalidMetadata(String),

    #[error("chunk stream failure: {0}")]
    Ingest(String),

    #[error("capture `{capture_id}` exceeded the {limit}-byte assembly ceiling")]
    CaptureTooLarge { capture_id: String, limit: u64 },

    #[error("received a chunk for unknown or already-finalized capture `{0}`")]
    UnknownCapture(String),

    #[error("WARC record assembly failed: {0}")]
    WarcAssembly(String),

    #[error("Parquet batch write failed: {0}")]
    BatchWrite(String),

    #[error("object store failure: {0}")]
    ObjectStore(String),
}

impl VnetError {
    /// Whether the caller (the ingest loop) should keep running after this
    /// error, versus treat it as fatal to the whole harvester process.
    ///
    /// A single malformed or oversized capture should never take the process
    /// down — it is dropped and logged. Batch-writer and object-store
    /// failures are surfaced as fatal by default since they likely mean the
    /// destination is unreachable and retrying per-capture will not help;
    /// wire real retry/backoff here once the object store adapter exists.
    pub fn is_fatal(&self) -> bool {
        match self {
            Self::InvalidMetadata(_)
            | Self::CaptureTooLarge { .. }
            | Self::UnknownCapture(_)
            | Self::WarcAssembly(_) => false,
            Self::Ingest(_) | Self::BatchWrite(_) | Self::ObjectStore(_) => true,
        }
    }
}
