use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};

use async_trait::async_trait;
use bytes::Bytes;
use proto::{
    component::{
        AbiVersion, ComponentContract, ComponentDescriptor, ComponentId, ComponentVersion,
        ContractId,
    },
    object::{ContentDigest, ObjectRef, SignatureAlgorithm, SignedObjectRef, SigningKeyId},
    tenant::context::ExecutionContext,
    work::{IdempotencyKey, MessageId, StepKind, TypedObjectRef, WorkEnvelope},
};
use tokio::sync::mpsc;
use vrun::{
    BlobStore, BlobStream, CompiledComponent, ComponentEngine, ComponentOutput, Delivery,
    DiskArtifactCache, FailureDisposition, ModuleCache, Runner, RunnerConfig, Subsystem,
    TrustVerifier, WorkBus,
};

struct Blobs {
    objects: BTreeMap<String, Vec<u8>>,
    opens: AtomicUsize,
}

#[async_trait]
impl BlobStore for Blobs {
    async fn open(&self, object: &ObjectRef) -> anyhow::Result<BlobStream> {
        self.opens.fetch_add(1, Ordering::SeqCst);
        let bytes = self
            .objects
            .get(object.object_key())
            .ok_or_else(|| anyhow::anyhow!("missing test object"))?
            .clone();
        let (tx, rx) = mpsc::channel(2);
        tx.send(Ok(Bytes::from(bytes))).await?;
        drop(tx);
        Ok(rx)
    }
}

struct Verifier {
    calls: AtomicUsize,
}
#[async_trait]
impl TrustVerifier for Verifier {
    async fn verify(&self, _object: &SignedObjectRef) -> anyhow::Result<()> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
}

struct Compiled {
    bytes: usize,
}
impl CompiledComponent for Compiled {
    fn estimated_bytes(&self) -> usize {
        self.bytes
    }
}

struct Engine {
    compiles: AtomicUsize,
    executions: AtomicUsize,
}
#[async_trait]
impl ComponentEngine for Engine {
    async fn compile(
        &self,
        _descriptor: &ComponentDescriptor,
        _wasm_path: &Path,
    ) -> anyhow::Result<Arc<dyn CompiledComponent>> {
        self.compiles.fetch_add(1, Ordering::SeqCst);
        Ok(Arc::new(Compiled { bytes: 64 }))
    }
    async fn execute(
        &self,
        _component: Arc<dyn CompiledComponent>,
        _envelope: &WorkEnvelope,
        _policy: &vrun::ExecutionPolicy,
    ) -> anyhow::Result<ComponentOutput> {
        self.executions.fetch_add(1, Ordering::SeqCst);
        Ok(ComponentOutput {
            objects: Vec::new(),
            emitted_records: 1,
        })
    }
}

struct Policy {
    authorizations: AtomicUsize,
    finalizations: AtomicUsize,
}
#[async_trait]
impl Subsystem for Policy {
    async fn authorize(
        &self,
        envelope: &WorkEnvelope,
        descriptor: &ComponentDescriptor,
        _manifest_path: &Path,
    ) -> anyhow::Result<vrun::ExecutionPolicy> {
        anyhow::ensure!(envelope.step == StepKind::Extract, "wrong step");
        anyhow::ensure!(
            descriptor.implements == ComponentContract::DecodeDocument,
            "wrong component contract"
        );
        self.authorizations.fetch_add(1, Ordering::SeqCst);
        Ok(vrun::ExecutionPolicy {
            maximum_memory_bytes: 1024,
            maximum_fuel: 1000,
            timeout_ms: 1000,
            maximum_output_bytes: 1024,
            allowed_host_capabilities: BTreeSet::new(),
        })
    }
    async fn finalize(
        &self,
        _envelope: &WorkEnvelope,
        output: ComponentOutput,
    ) -> anyhow::Result<()> {
        anyhow::ensure!(output.emitted_records == 1, "wrong output");
        self.finalizations.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
}

struct EmptyBus;
#[async_trait]
impl WorkBus for EmptyBus {
    async fn receive(&self) -> anyhow::Result<Option<Delivery>> {
        Ok(None)
    }
    async fn acknowledge(&self, _token: &str) -> anyhow::Result<()> {
        Ok(())
    }
    async fn fail(
        &self,
        _token: &str,
        _disposition: FailureDisposition,
        _reason: &str,
    ) -> anyhow::Result<()> {
        Ok(())
    }
}

fn object(key: &str, bytes: &[u8], media_type: &str) -> anyhow::Result<ObjectRef> {
    ObjectRef::immutable(
        "primary",
        "test",
        key,
        ContentDigest::blake3(blake3::hash(bytes).to_hex().to_string())?,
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

fn cache_path(name: &str) -> std::path::PathBuf {
    std::env::temp_dir().join(format!("vrun-{name}-{}", std::process::id()))
}

#[tokio::test]
async fn cache_streams_and_verifies_blake3_objects() -> anyhow::Result<()> {
    let root = cache_path("valid-cache");
    let bytes = b"component bytes";
    let reference = object("component.wasm", bytes, "application/wasm")?;
    let blobs = Blobs {
        objects: BTreeMap::from([("component.wasm".into(), bytes.to_vec())]),
        opens: AtomicUsize::new(0),
    };
    let cache = DiskArtifactCache::new(&root, 1024)?;
    let first = cache.materialize(&reference, &blobs).await?;
    let second = cache.materialize(&reference, &blobs).await?;
    assert_eq!(first, second);
    assert_eq!(blobs.opens.load(Ordering::SeqCst), 1);
    tokio::fs::remove_dir_all(root).await?;
    Ok(())
}

#[tokio::test]
async fn cache_rejects_digest_mismatch() -> anyhow::Result<()> {
    let root = cache_path("invalid-cache");
    let expected = object("component.wasm", b"expected", "application/wasm")?;
    let blobs = Blobs {
        objects: BTreeMap::from([("component.wasm".into(), b"tampered".to_vec())]),
        opens: AtomicUsize::new(0),
    };
    let result = DiskArtifactCache::new(&root, 1024)?
        .materialize(&expected, &blobs)
        .await;
    assert!(result.is_err());
    if tokio::fs::try_exists(&root).await? {
        tokio::fs::remove_dir_all(root).await?;
    }
    Ok(())
}

#[tokio::test]
async fn repeated_work_reuses_compiled_component() -> anyhow::Result<()> {
    let root = cache_path("runner");
    let wasm = b"wasm component".to_vec();
    let artifact = object("component.wasm", &wasm, "application/wasm")?;
    let descriptor = ComponentDescriptor::validated(
        ComponentId::declared("test.decoder")?,
        ComponentVersion::declared("1")?,
        ComponentContract::DecodeDocument,
        artifact.clone(),
        AbiVersion::declared("extract.decode.v1")?,
        BTreeSet::new(),
        BTreeSet::from([ContractId::declared("document.blocks")?]),
    )?;
    let descriptor_bytes = serde_json::to_vec(&descriptor)?;
    let descriptor_ref = signed(
        "component_descriptor",
        object("descriptor.json", &descriptor_bytes, "application/json")?,
    )?;
    let manifest_bytes = b"manifest".to_vec();
    let manifest_ref = signed(
        "extract_manifest",
        object("manifest.bin", &manifest_bytes, "application/octet-stream")?,
    )?;
    let input = object("input.html", b"<html></html>", "text/html")?;
    let envelope = WorkEnvelope::validated(
        1,
        MessageId::issued("message-1")?,
        IdempotencyKey::issued("job-1:decode")?,
        ExecutionContext::public("execution-1", "trace-1"),
        StepKind::Extract,
        "decode",
        manifest_ref,
        descriptor_ref,
        vec![TypedObjectRef {
            contract: ContractId::declared("artifact.html")?,
            object: input,
        }],
        0,
        None,
    )?;
    let blobs = Arc::new(Blobs {
        objects: BTreeMap::from([
            ("component.wasm".into(), wasm),
            ("descriptor.json".into(), descriptor_bytes),
            ("manifest.bin".into(), manifest_bytes),
        ]),
        opens: AtomicUsize::new(0),
    });
    let verifier = Arc::new(Verifier {
        calls: AtomicUsize::new(0),
    });
    let engine = Arc::new(Engine {
        compiles: AtomicUsize::new(0),
        executions: AtomicUsize::new(0),
    });
    let policy = Arc::new(Policy {
        authorizations: AtomicUsize::new(0),
        finalizations: AtomicUsize::new(0),
    });
    let runner = Runner::new(
        RunnerConfig {
            maximum_descriptor_bytes: 1024 * 1024,
            dead_letter_after_attempt: 3,
        },
        Arc::new(EmptyBus),
        blobs,
        verifier,
        engine.clone(),
        policy.clone(),
        DiskArtifactCache::new(&root, 1024 * 1024)?,
        ModuleCache::spawn(1024)?,
    );
    runner.process(&envelope).await?;
    runner.process(&envelope).await?;
    assert_eq!(engine.compiles.load(Ordering::SeqCst), 1);
    assert_eq!(engine.executions.load(Ordering::SeqCst), 2);
    assert_eq!(policy.finalizations.load(Ordering::SeqCst), 2);
    tokio::fs::remove_dir_all(root).await?;
    Ok(())
}
