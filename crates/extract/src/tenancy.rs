use std::sync::Arc;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use proto::tenant::context::{ExecutionContext, TenantContext};

use crate::artifact::ArtifactReader;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtifactLocator {
    pub artifact_id: String,
    pub bucket: String,
    pub object_key: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CandidatePartition {
    pub bucket: String,
    pub object_key: String,
    pub checksum_blake3: String,
    pub rows: u64,
    pub bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CandidateSetManifest {
    pub candidate_set_id: String,
    pub ingestion_id: String,
    pub source_type: String,
    pub schema_id: String,
    pub schema_revision: u32,
    pub partitions: Arc<[CandidatePartition]>,
}

impl CandidateSetManifest {
    pub fn validate(&self) -> anyhow::Result<()> {
        anyhow::ensure!(
            !self.partitions.is_empty(),
            "candidate set has no partitions"
        );
        anyhow::ensure!(
            self.partitions
                .iter()
                .all(|part| part.rows > 0 && part.bytes > 0),
            "candidate partitions must be non-empty"
        );
        Ok(())
    }
}

/// Extract-specific private authority resolved from the shared authenticated
/// tenant context. It contains references, never secret values.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrivateExtractCapability {
    tenant: Arc<TenantContext>,
    evidence_bucket: String,
    evidence_credential_ref: String,
    candidate_bucket: String,
    candidate_credential_ref: String,
}

impl PrivateExtractCapability {
    pub fn from_authenticated_route(
        tenant: Arc<TenantContext>,
        evidence_bucket: impl Into<String>,
        evidence_credential_ref: impl Into<String>,
        candidate_bucket: impl Into<String>,
        candidate_credential_ref: impl Into<String>,
    ) -> anyhow::Result<Self> {
        let value = Self {
            tenant,
            evidence_bucket: evidence_bucket.into(),
            evidence_credential_ref: evidence_credential_ref.into(),
            candidate_bucket: candidate_bucket.into(),
            candidate_credential_ref: candidate_credential_ref.into(),
        };
        for (name, field) in [
            ("evidence bucket", value.evidence_bucket.as_str()),
            (
                "evidence credential",
                value.evidence_credential_ref.as_str(),
            ),
            ("candidate bucket", value.candidate_bucket.as_str()),
            (
                "candidate credential",
                value.candidate_credential_ref.as_str(),
            ),
        ] {
            anyhow::ensure!(!field.trim().is_empty(), "{name} is empty");
        }
        Ok(value)
    }
    pub fn tenant(&self) -> &Arc<TenantContext> {
        &self.tenant
    }
    pub fn evidence_bucket(&self) -> &str {
        &self.evidence_bucket
    }
    pub fn evidence_credential_ref(&self) -> &str {
        &self.evidence_credential_ref
    }
    pub fn candidate_bucket(&self) -> &str {
        &self.candidate_bucket
    }
    pub fn candidate_credential_ref(&self) -> &str {
        &self.candidate_credential_ref
    }
}

#[derive(Debug, Clone)]
pub struct PublicArtifactRequest {
    pub context: Arc<ExecutionContext>,
    pub artifact: ArtifactLocator,
}

#[derive(Debug, Clone)]
pub struct PrivateArtifactRequest {
    pub context: Arc<ExecutionContext>,
    pub capability: Arc<PrivateExtractCapability>,
    pub artifact: ArtifactLocator,
}

#[derive(Debug, Clone)]
pub struct PublicCandidateWrite {
    pub context: Arc<ExecutionContext>,
    pub manifest: Arc<CandidateSetManifest>,
}

#[derive(Debug, Clone)]
pub struct PrivateCandidateWrite {
    pub context: Arc<ExecutionContext>,
    pub capability: Arc<PrivateExtractCapability>,
    pub manifest: Arc<CandidateSetManifest>,
}

#[async_trait]
pub trait ArtifactStore: Send + Sync {
    async fn open_public(
        &self,
        request: PublicArtifactRequest,
    ) -> anyhow::Result<Box<dyn ArtifactReader>>;
    async fn open_private(
        &self,
        request: PrivateArtifactRequest,
    ) -> anyhow::Result<Box<dyn ArtifactReader>>;
}

#[async_trait]
pub trait CandidateSetWriter: Send + Sync {
    async fn write_public(&self, write: PublicCandidateWrite) -> anyhow::Result<()>;
    async fn write_private(&self, write: PrivateCandidateWrite) -> anyhow::Result<()>;
}

pub fn validate_private_artifact(request: &PrivateArtifactRequest) -> anyhow::Result<()> {
    let context_tenant = request
        .context
        .scope
        .private_tenant()
        .ok_or_else(|| anyhow::anyhow!("private artifact request has public context"))?;
    anyhow::ensure!(
        context_tenant == request.capability.tenant().as_ref(),
        "artifact capability does not match authenticated tenant context"
    );
    anyhow::ensure!(
        request.artifact.bucket == request.capability.evidence_bucket(),
        "private artifact escaped its tenant evidence bucket"
    );
    Ok(())
}

pub fn validate_private_candidates(write: &PrivateCandidateWrite) -> anyhow::Result<()> {
    let context_tenant = write
        .context
        .scope
        .private_tenant()
        .ok_or_else(|| anyhow::anyhow!("private candidate write has public context"))?;
    anyhow::ensure!(
        context_tenant == write.capability.tenant().as_ref(),
        "candidate capability does not match authenticated tenant context"
    );
    write.manifest.validate()?;
    anyhow::ensure!(
        write
            .manifest
            .partitions
            .iter()
            .all(|part| { part.bucket == write.capability.candidate_bucket() }),
        "private candidate output escaped its tenant candidate bucket"
    );
    Ok(())
}
