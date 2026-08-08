use std::sync::Arc;

use extractlib::tenancy::{
    ArtifactLocator, CandidateSetManifest, PrivateArtifactRequest,
    PrivateCandidateWrite, PrivateExtractCapability, validate_private_artifact,
    validate_private_candidates,
};
use proto::tenant::{cand_context::CandidateConext, cand_po::CandidatePartitionObject, context::{ExecutionContext, TenantContext, TenantId}};

fn tenant(id: &str) -> anyhow::Result<Arc<TenantContext>> {
    Ok(Arc::new(TenantContext::from_authenticated_route(
        TenantId::from_authenticated_claim(id)?,
        "cell-a",
        1,
    )?))
}

fn capability(id: &str) -> anyhow::Result<Arc<PrivateExtractCapability>> {
    Ok(Arc::new(
        PrivateExtractCapability::from_authenticated_route(
            tenant(id)?,
            format!("evidence-{id}"),
            format!("secret/evidence/{id}"),
            format!("candidates-{id}"),
            format!("secret/candidates/{id}"),
        )?,
    ))
}

fn context(id: &str) -> anyhow::Result<Arc<ExecutionContext>> {
    Ok(Arc::new(ExecutionContext::private(
        "execution",
        "trace",
        tenant(id)?,
    )))
}

fn manifest(bucket: &str) -> Arc<CandidateSetManifest> {

    let candidate_context = CandidateConext {
        candidate_set_id: "set-1".into(),
        ingestion_id: "set-1".into(),
        source_type: "sec.num".into(),
        schema_id: "sec.num".into(),
        schema_revision: 1,
    };

    Arc::new(CandidateSetManifest {
        candidate_context,
        partitions: Arc::from([CandidatePartitionObject {
            bucket: bucket.into(),
            object_key: "set-1/part-0.parquet".into(),
            checksum_blake3: "abc".into(),
            rows: 100,
            bytes: 4096,
        }]),
    })
}

#[test]
fn accepts_matching_private_artifact_route() -> anyhow::Result<()> {
    let request = PrivateArtifactRequest {
        context: context("acme")?,
        capability: capability("acme")?,
        artifact: ArtifactLocator {
            artifact_id: "artifact-1".into(),
            bucket: "evidence-acme".into(),
            object_key: "uploads/1".into(),
        },
    };
    validate_private_artifact(&request)
}

#[test]
fn rejects_another_tenants_artifact_capability() -> anyhow::Result<()> {
    let request = PrivateArtifactRequest {
        context: context("acme")?,
        capability: capability("other")?,
        artifact: ArtifactLocator {
            artifact_id: "artifact-1".into(),
            bucket: "evidence-other".into(),
            object_key: "uploads/1".into(),
        },
    };
    assert!(validate_private_artifact(&request).is_err());
    Ok(())
}

#[test]
fn rejects_private_artifact_in_another_bucket() -> anyhow::Result<()> {
    let request = PrivateArtifactRequest {
        context: context("acme")?,
        capability: capability("acme")?,
        artifact: ArtifactLocator {
            artifact_id: "artifact-1".into(),
            bucket: "evidence-other".into(),
            object_key: "uploads/1".into(),
        },
    };
    assert!(validate_private_artifact(&request).is_err());
    Ok(())
}

#[test]
fn accepts_candidates_in_tenant_candidate_bucket() -> anyhow::Result<()> {
    let write = PrivateCandidateWrite {
        context: context("acme")?,
        capability: capability("acme")?,
        manifest: manifest("candidates-acme"),
    };
    validate_private_candidates(&write)
}

#[test]
fn rejects_candidate_partition_in_another_tenants_bucket() -> anyhow::Result<()> {
    let write = PrivateCandidateWrite {
        context: context("acme")?,
        capability: capability("acme")?,
        manifest: manifest("candidates-other"),
    };
    assert!(validate_private_candidates(&write).is_err());
    Ok(())
}
