use std::path::PathBuf;

#[derive(Debug, thiserror::Error)]
pub enum ArtifactError {
    #[error("artifact reference was not authorized: {0}")]
    Unauthorized(String),
    #[error("artifact policy rejected the reference: {0}")]
    Policy(String),
    #[error("unsupported digest algorithm: {0}")]
    UnsupportedDigest(String),
    #[error("invalid BLAKE3 digest: {0}")]
    InvalidDigest(String),
    #[error("artifact exceeded the {maximum_bytes}-byte limit")]
    TooLarge { maximum_bytes: u64 },
    #[error("artifact length mismatch: expected {expected}, received {actual}")]
    SizeMismatch { expected: u64, actual: u64 },
    #[error("artifact digest mismatch: expected {expected}, received {actual}")]
    DigestMismatch { expected: String, actual: String },
    #[error("object storage operation failed: {0}")]
    Storage(#[from] object_store::Error),
    #[error("invalid object-storage path: {0}")]
    ObjectPath(#[from] object_store::path::Error),
    #[error("filesystem operation failed for {path}: {source}")]
    Filesystem {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
}

impl ArtifactError {
    pub(crate) fn filesystem(path: impl Into<PathBuf>, source: std::io::Error) -> Self {
        Self::Filesystem {
            path: path.into(),
            source,
        }
    }
}
