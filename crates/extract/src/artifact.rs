use std::io::Cursor;

use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ArtifactDescriptor {
    pub artifact_id: String,
    pub source_doc_id: String,
    pub content_type: Option<String>,
    pub source_url: Option<String>,
    pub sha256: String,
    pub size_bytes: u64,
}

/// Runtime-owned access to immutable artifact bytes.
///
/// MinIO, WARC and upload implementations can implement this trait without
/// giving an extractor object-store credentials. `materialize` is intentionally
/// bounded for libraries which require random access to a complete file.
pub trait ArtifactReader: Send {
    fn descriptor(&self) -> &ArtifactDescriptor;
    fn materialize(&mut self, maximum_bytes: u64) -> Result<Vec<u8>>;
}

pub struct InMemoryArtifact {
    descriptor: ArtifactDescriptor,
    bytes: Cursor<Vec<u8>>,
}

impl InMemoryArtifact {
    pub fn new(
        artifact_id: impl Into<String>,
        source_doc_id: impl Into<String>,
        source_url: Option<String>,
        content_type: Option<String>,
        bytes: Vec<u8>,
    ) -> Self {
        use sha2::{Digest, Sha256};

        let sha256 = hex::encode(Sha256::digest(&bytes));
        let descriptor = ArtifactDescriptor {
            artifact_id: artifact_id.into(),
            source_doc_id: source_doc_id.into(),
            content_type,
            source_url,
            sha256,
            size_bytes: bytes.len() as u64,
        };

        Self {
            descriptor,
            bytes: Cursor::new(bytes),
        }
    }
}

impl ArtifactReader for InMemoryArtifact {
    fn descriptor(&self) -> &ArtifactDescriptor {
        &self.descriptor
    }

    fn materialize(&mut self, maximum_bytes: u64) -> Result<Vec<u8>> {
        if self.descriptor.size_bytes > maximum_bytes {
            bail!(
                "artifact {} is {} bytes; component limit is {} bytes",
                self.descriptor.artifact_id,
                self.descriptor.size_bytes,
                maximum_bytes
            );
        }

        Ok(self.bytes.get_ref().clone())
    }
}
