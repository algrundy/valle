use std::path::{Path, PathBuf};

use async_trait::async_trait;
use bytes::Bytes;

use crate::objects::{ContentDigest, ObjectRef, SignedObjectRef};

#[derive(Debug, Clone)]
pub struct VerifiedArtifact {
    path: PathBuf,
    digest: ContentDigest,
    size_bytes: u64,
}

impl VerifiedArtifact {
    /// Constructs the proof object after an artifact adapter has verified the
    /// file's size, digest, authorization, and storage policy.
    pub fn from_verified_path(path: PathBuf, digest: ContentDigest, size_bytes: u64) -> Self {
        Self {
            path,
            digest,
            size_bytes,
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
    pub fn digest(&self) -> &ContentDigest {
        &self.digest
    }
    pub fn size_bytes(&self) -> u64 {
        self.size_bytes
    }
}

#[async_trait]
pub trait ArtifactStore: Send + Sync {
    async fn read(&self, object: &ObjectRef) -> anyhow::Result<Bytes>;
}

#[async_trait]
pub trait ArtifactResolver: Send + Sync {
    async fn resolve(&self, object: &ObjectRef) -> anyhow::Result<VerifiedArtifact>;
    async fn resolve_signed(&self, object: &SignedObjectRef) -> anyhow::Result<VerifiedArtifact>;
}
