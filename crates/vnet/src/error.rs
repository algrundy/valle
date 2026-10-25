use thiserror::Error;

#[derive(Debug, Error)]
pub enum VnetError {
    #[error("invalid capture metadata: {0}")]
    InvalidMetadata(String),

    #[error("broker failure: {0}")]
    Ingest(String),

    #[error("capture `{capture_id}` exceeded the {limit}-byte ceiling")]
    CaptureTooLarge { capture_id: String, limit: u64 },

    /// Staged bytes disagree with the reference (size or digest).
    #[error("corrupt staged capture: {0}")]
    Corrupt(String),

    /// The capture ID is already committed with different bytes.
    #[error("capture `{0}` was already committed with different bytes")]
    Conflict(String),

    #[error("staged object for capture `{0}` is missing")]
    MissingObject(String),

    #[error("WARC record assembly failed: {0}")]
    WarcAssembly(String),

    #[error("Parquet batch write failed: {0}")]
    BatchWrite(String),

    #[error("object store failure: {0}")]
    ObjectStore(String),
}

impl VnetError {
    /// Permanent errors are quarantined (DLQ + terminate delivery). Everything
    /// else is transient: the reference is redelivered and intake pauses.
    pub fn is_permanent(&self) -> bool {
        matches!(
            self,
            Self::InvalidMetadata(_)
                | Self::CaptureTooLarge { .. }
                | Self::Corrupt(_)
                | Self::Conflict(_)
                | Self::WarcAssembly(_)
        )
    }
}
