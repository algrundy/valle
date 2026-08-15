use std::sync::{
    Arc,
    atomic::{AtomicU64, AtomicUsize, Ordering},
};

use async_trait::async_trait;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use bytes::Bytes;
use ed25519_dalek::{Signer, SigningKey};
use object_store::{ObjectStoreExt, PutPayload, memory::InMemory, path::Path};
use virgil_core::{
    artifacts::{ArtifactResolver, ArtifactStore},
    components::HostCapability,
    objects::{ContentDigest, ObjectRef, SignedObjectRef},
};
use vworker::adapters::{
    CachedArtifactResolver, DataClients, DescriptorKeyring, MinioArtifactStore, MinioObjectStores,
    VactAbi, WasmtimeVactEngine, descriptor_signature_payload,
};

static CACHE_COUNTER: AtomicU64 = AtomicU64::new(1);

struct CountingStore {
    object: ObjectRef,
    bytes: Bytes,
    reads: AtomicUsize,
}

#[async_trait]
impl ArtifactStore for CountingStore {
    async fn read(&self, object: &ObjectRef) -> anyhow::Result<Bytes> {
        anyhow::ensure!(object == &self.object, "unexpected object");
        self.reads.fetch_add(1, Ordering::Relaxed);
        Ok(self.bytes.clone())
    }
}

#[tokio::test]
async fn minio_store_reads_only_an_exact_registered_route() -> anyhow::Result<()> {
    let bytes = Bytes::from_static(b"cik,name\n123,Acme\n");
    let backend = Arc::new(InMemory::new());
    backend
        .put(
            &Path::parse("inputs/companies.csv")?,
            PutPayload::from(bytes.clone()),
        )
        .await?;

    let mut routes = MinioObjectStores::default();
    routes.register("primary", "evidence", backend)?;
    let adapter = MinioArtifactStore::new(routes, 1024)?;

    let object = object_ref("primary", "evidence", "inputs/companies.csv", &bytes)?;
    assert_eq!(adapter.read(&object).await?, bytes);

    let wrong_bucket = object_ref("primary", "another-bucket", "inputs/companies.csv", &bytes)?;
    let error = adapter
        .read(&wrong_bucket)
        .await
        .expect_err("an unregistered bucket must fail closed");
    assert!(error.to_string().contains("no object store registered"));
    Ok(())
}

#[tokio::test]
async fn minio_store_rejects_digest_mismatch() -> anyhow::Result<()> {
    let actual = Bytes::from_static(b"actual bytes");
    let claimed = Bytes::from_static(b"different bytes");
    let backend = Arc::new(InMemory::new());
    backend
        .put(
            &Path::parse("objects/input.csv")?,
            PutPayload::from(actual.clone()),
        )
        .await?;

    let mut routes = MinioObjectStores::default();
    routes.register("primary", "evidence", backend)?;
    let adapter = MinioArtifactStore::new(routes, 1024)?;
    let object = ObjectRef::immutable(
        "primary",
        "evidence",
        "objects/input.csv",
        ContentDigest::blake3(blake3::hash(&claimed).to_hex().to_string())?,
        actual.len() as u64,
        "text/csv",
    )?;

    let error = adapter
        .read(&object)
        .await
        .expect_err("digest mismatch must fail");
    assert!(error.to_string().contains("digest mismatch"));
    Ok(())
}

#[tokio::test]
async fn minio_store_rejects_size_mismatch_before_returning_bytes() -> anyhow::Result<()> {
    let bytes = Bytes::from_static(b"some bytes");
    let backend = Arc::new(InMemory::new());
    backend
        .put(
            &Path::parse("objects/input.csv")?,
            PutPayload::from(bytes.clone()),
        )
        .await?;

    let mut routes = MinioObjectStores::default();
    routes.register("primary", "evidence", backend)?;
    let adapter = MinioArtifactStore::new(routes, 1024)?;
    let object = ObjectRef::immutable(
        "primary",
        "evidence",
        "objects/input.csv",
        ContentDigest::blake3(blake3::hash(&bytes).to_hex().to_string())?,
        bytes.len() as u64 + 1,
        "text/csv",
    )?;

    let error = adapter
        .read(&object)
        .await
        .expect_err("size mismatch must fail");
    assert!(error.to_string().contains("size does not match"));
    Ok(())
}

#[test]
fn wasmtime_engine_keeps_demo_and_production_abis_distinct() -> anyhow::Result<()> {
    let demo = WasmtimeVactEngine::new(VactAbi::DemoV0_1)?;
    let production = WasmtimeVactEngine::new(VactAbi::ComponentV1)?;

    assert_eq!(demo.abi(), VactAbi::DemoV0_1);
    assert_eq!(production.abi(), VactAbi::ComponentV1);
    assert_ne!(demo.abi(), production.abi());
    Ok(())
}

#[tokio::test]
async fn artifact_cache_downloads_once_and_reuses_verified_disk_content() -> anyhow::Result<()> {
    let bytes = Bytes::from_static(b"immutable component bytes");
    let object = object_ref("primary", "components", "components/example.wasm", &bytes)?;
    let store = Arc::new(CountingStore {
        object: object.clone(),
        bytes,
        reads: AtomicUsize::new(0),
    });
    let root = cache_root("reuse");
    let artifact_store: Arc<dyn ArtifactStore> = store.clone();
    let resolver =
        CachedArtifactResolver::new(artifact_store, &root, 1024, DescriptorKeyring::default())
            .await?;
    let first = resolver.resolve(&object).await?;
    let second = resolver.resolve(&object).await?;
    assert_eq!(first.path(), second.path());
    assert_eq!(store.reads.load(Ordering::Relaxed), 1);

    // A restarted worker verifies the existing file once, then adopts it
    // without downloading it from MinIO again.
    let artifact_store: Arc<dyn ArtifactStore> = store.clone();
    let restarted =
        CachedArtifactResolver::new(artifact_store, &root, 1024, DescriptorKeyring::default())
            .await?;
    restarted.resolve(&object).await?;
    assert_eq!(store.reads.load(Ordering::Relaxed), 1);
    std::fs::remove_dir_all(root)?;
    Ok(())
}

#[tokio::test]
async fn signed_descriptor_requires_a_trusted_valid_ed25519_signature() -> anyhow::Result<()> {
    let bytes = Bytes::from_static(br#"{"component":"signed"}"#);
    let object = object_ref("primary", "components", "descriptors/signed.json", &bytes)?;
    let store = Arc::new(CountingStore {
        object: object.clone(),
        bytes,
        reads: AtomicUsize::new(0),
    });
    let signing = SigningKey::from_bytes(&[7_u8; 32]);
    let keyring = DescriptorKeyring::from_json(
        &serde_json::json!({
            "release": STANDARD.encode(signing.verifying_key().as_bytes())
        })
        .to_string(),
    )?;
    let mut signed = SignedObjectRef {
        payload_kind: "component_descriptor".into(),
        schema_version: 1,
        object,
        signing_key_id: "release".into(),
        signature: vec![1],
    };
    signed.signature = signing
        .sign(&descriptor_signature_payload(&signed)?)
        .to_bytes()
        .to_vec();
    let root = cache_root("signature");
    let artifact_store: Arc<dyn ArtifactStore> = store.clone();
    let resolver = CachedArtifactResolver::new(artifact_store, &root, 1024, keyring).await?;
    resolver.resolve_signed(&signed).await?;
    signed.signature[0] ^= 1;
    assert!(resolver.resolve_signed(&signed).await.is_err());
    assert_eq!(store.reads.load(Ordering::Relaxed), 1);
    std::fs::remove_dir_all(root)?;
    Ok(())
}

#[test]
fn database_clients_are_inaccessible_without_the_exact_component_grant() {
    let clients = DataClients::default();
    let none = std::collections::BTreeSet::new();
    assert!(clients.clickhouse(&none).is_err());
    assert!(clients.postgres(&none).is_err());

    let clickhouse = std::collections::BTreeSet::from([HostCapability::ReadClickhouse]);
    let error = clients
        .clickhouse(&clickhouse)
        .err()
        .expect("a grant cannot manufacture an unconfigured client");
    assert!(error.to_string().contains("not configured"));
}

fn cache_root(label: &str) -> std::path::PathBuf {
    std::env::temp_dir().join(format!(
        "vworker-cache-test-{label}-{}-{}",
        std::process::id(),
        CACHE_COUNTER.fetch_add(1, Ordering::Relaxed)
    ))
}

fn object_ref(store_id: &str, bucket: &str, key: &str, bytes: &Bytes) -> anyhow::Result<ObjectRef> {
    ObjectRef::immutable(
        store_id,
        bucket,
        key,
        ContentDigest::blake3(blake3::hash(bytes).to_hex().to_string())?,
        bytes.len() as u64,
        "text/csv",
    )
}
