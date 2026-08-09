use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContentDigest {
    pub algorithm: String,
    pub value: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtifactReference {
    pub bucket: String,
    pub key: String,
    pub digest: ContentDigest,
    pub size_bytes: u64,
    /// Canonical bytes covered by the external signature scheme.
    #[serde(default)]
    pub authorization: Vec<u8>,
}

/// A local artifact that passed authorization, policy, size and digest checks.
///
/// Construction is private so callers cannot label an arbitrary path verified.
#[derive(Debug, Clone)]
pub struct VerifiedArtifact {
    path: PathBuf,
    digest: ContentDigest,
    size_bytes: u64,
}

impl VerifiedArtifact {
    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn digest(&self) -> &ContentDigest {
        &self.digest
    }

    pub fn size_bytes(&self) -> u64 {
        self.size_bytes
    }

    pub(crate) fn new(path: PathBuf, digest: ContentDigest, size_bytes: u64) -> Self {
        Self {
            path,
            digest,
            size_bytes,
        }
    }
}
