use std::{collections::BTreeSet, sync::Arc};

use async_trait::async_trait;
use extract::{
    ExtractSubsystem, ExtractionManifest, ExtractionOutputPublisher, ExtractionStage, StageKind,
    StageLimits,
};
use proto::{
    component::{
        AbiVersion, ComponentContract, ComponentDescriptor, ComponentId, ComponentVersion,
        ContractId, HostCapability,
    },
    object::{ContentDigest, ObjectRef, SignatureAlgorithm, SignedObjectRef, SigningKeyId},
    tenant::context::{ExecutionContext, TenantContext, TenantId},
    work::{IdempotencyKey, MessageId, StepKind, TypedObjectRef, WorkEnvelope},
};
use tokio::sync::mpsc;
use vrun::{ComponentOutput, Subsystem};

struct Published {
    stage_id: String,
    outputs: Vec<TypedObjectRef>,
    tenant: Option<String>,
}
struct Publisher {
    tx: mpsc::Sender<Published>,
}

#[async_trait]
impl ExtractionOutputPublisher for Publisher {
    async fn publish(
        &self,
        execution: &ExecutionContext,
        _idempotency_key: &IdempotencyKey,
        stage_id: &str,
        outputs: Vec<TypedObjectRef>,
    ) -> anyhow::Result<()> {
        let tenant = execution
            .scope
            .private_tenant()
            .map(|value| value.tenant_id().as_str().to_owned());
        self.tx
            .send(Published {
                stage_id: stage_id.to_owned(),
                outputs,
                tenant,
            })
            .await?;
        Ok(())
    }
}

fn digest(bytes: &[u8]) -> anyhow::Result<ContentDigest> {
    ContentDigest::blake3(blake3::hash(bytes).to_hex().to_string())
}

fn object(key: &str, bytes: &[u8], media_type: &str) -> anyhow::Result<ObjectRef> {
    ObjectRef::immutable(
        "primary",
        "extract-test",
        key,
        digest(bytes)?,
        u64::try_from(bytes.len())?,
        media_type,
    )
}

fn signed(kind: &str, object: ObjectRef) -> anyhow::Result<SignedObjectRef> {
    SignedObjectRef::from_verified_metadata(
        kind,
        1,
        object,
        SigningKeyId::from_trust_store("test-release")?,
        SignatureAlgorithm::Ed25519,
        vec![1; 64],
    )
}

fn stage(capabilities: BTreeSet<HostCapability>) -> anyhow::Result<ExtractionStage> {
    Ok(ExtractionStage {
        stage_id: "decode-html".into(),
        kind: StageKind::Decode,
        component_id: ComponentId::declared("html.decoder")?,
        component_version: ComponentVersion::declared("1")?,
        accepts: BTreeSet::from([ContractId::declared("artifact.html")?]),
        emits: BTreeSet::from([ContractId::declared("document.blocks")?]),
        allowed_host_capabilities: capabilities,
        limits: StageLimits {
            maximum_memory_bytes: 64 * 1024 * 1024,
            maximum_fuel: 1_000_000,
            timeout_ms: 5_000,
            maximum_output_bytes: 16 * 1024 * 1024,
        },
    })
}

fn descriptor(capabilities: BTreeSet<HostCapability>) -> anyhow::Result<ComponentDescriptor> {
    ComponentDescriptor::validated(
        ComponentId::declared("html.decoder")?,
        ComponentVersion::declared("1")?,
        ComponentContract::DecodeDocument,
        object("html-decoder.wasm", b"wasm", "application/wasm")?,
        AbiVersion::declared("extract.decode.v1")?,
        capabilities,
        BTreeSet::from([ContractId::declared("document.blocks")?]),
    )
}

async fn manifest_file(
    name: &str,
    manifest: &ExtractionManifest,
) -> anyhow::Result<std::path::PathBuf> {
    let path = std::env::temp_dir().join(format!(
        "extract-manifest-{name}-{}.json",
        std::process::id()
    ));
    tokio::fs::write(&path, serde_json::to_vec(manifest)?).await?;
    Ok(path)
}

fn envelope() -> anyhow::Result<WorkEnvelope> {
    let input = object("input.html", b"<html></html>", "text/html")?;
    let descriptor_ref = signed(
        "component_descriptor",
        object("descriptor.json", b"descriptor", "application/json")?,
    )?;
    let manifest_ref = signed(
        "extract_manifest",
        object("manifest.json", b"manifest", "application/json")?,
    )?;
    let tenant = Arc::new(TenantContext::from_authenticated_route(
        TenantId::from_authenticated_claim("acme")?,
        "cell-a",
        1,
    )?);
    WorkEnvelope::validated(
        1,
        MessageId::issued("message-1")?,
        IdempotencyKey::issued("extract:acme:document-1:decode-html")?,
        ExecutionContext::private("execution-1", "trace-1", tenant),
        StepKind::Extract,
        "decode-html",
        manifest_ref,
        descriptor_ref,
        vec![TypedObjectRef {
            contract: ContractId::declared("artifact.html")?,
            object: input,
        }],
        0,
        None,
    )
}

#[tokio::test]
async fn valid_stage_becomes_a_bounded_execution_policy() -> anyhow::Result<()> {
    let capabilities = BTreeSet::from([
        HostCapability::ReadInputObject,
        HostCapability::WriteIntermediateObject,
    ]);
    let manifest = ExtractionManifest::validated(1, "html", 1, vec![stage(capabilities.clone())?])?;
    let path = manifest_file("valid", &manifest).await?;
    let (tx, _rx) = mpsc::channel(1);
    let subsystem = ExtractSubsystem::new(Arc::new(Publisher { tx }));
    let policy = subsystem
        .authorize(&envelope()?, &descriptor(capabilities.clone())?, &path)
        .await?;
    assert_eq!(policy.maximum_memory_bytes, 64 * 1024 * 1024);
    assert_eq!(policy.allowed_host_capabilities, capabilities);
    tokio::fs::remove_file(path).await?;
    Ok(())
}

#[test]
fn extraction_component_cannot_request_network_capability() -> anyhow::Result<()> {
    let result = descriptor(BTreeSet::from([HostCapability::HttpApprovedSource]));
    assert!(result.is_err());
    Ok(())
}

#[tokio::test]
async fn input_contract_mismatch_is_rejected() -> anyhow::Result<()> {
    let mut expected = stage(BTreeSet::new())?;
    expected.accepts = BTreeSet::from([ContractId::declared("artifact.pdf")?]);
    let manifest = ExtractionManifest::validated(1, "pdf", 1, vec![expected])?;
    let path = manifest_file("mismatch", &manifest).await?;
    let (tx, _rx) = mpsc::channel(1);
    let subsystem = ExtractSubsystem::new(Arc::new(Publisher { tx }));
    assert!(
        subsystem
            .authorize(&envelope()?, &descriptor(BTreeSet::new())?, &path)
            .await
            .is_err()
    );
    tokio::fs::remove_file(path).await?;
    Ok(())
}

#[tokio::test]
async fn finalization_preserves_tenant_and_typed_outputs() -> anyhow::Result<()> {
    let (tx, mut rx) = mpsc::channel(1);
    let subsystem = ExtractSubsystem::new(Arc::new(Publisher { tx }));
    let output = TypedObjectRef {
        contract: ContractId::declared("document.blocks")?,
        object: object("blocks.cbor", b"blocks", "application/cbor")?,
    };
    subsystem
        .finalize(
            &envelope()?,
            ComponentOutput {
                objects: vec![output],
                emitted_records: 1,
            },
        )
        .await?;
    let published = rx
        .recv()
        .await
        .ok_or_else(|| anyhow::anyhow!("publisher emitted no result"))?;
    assert_eq!(published.stage_id, "decode-html");
    assert_eq!(published.outputs[0].contract.as_str(), "document.blocks");
    assert_eq!(published.tenant.as_deref(), Some("acme"));
    Ok(())
}

#[test]
fn duplicate_stage_ids_are_rejected() -> anyhow::Result<()> {
    let first = stage(BTreeSet::new())?;
    let second = first.clone();
    assert!(ExtractionManifest::validated(1, "duplicate", 1, vec![first, second]).is_err());
    Ok(())
}
