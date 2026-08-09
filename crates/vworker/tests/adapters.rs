use std::{any::Any, sync::Arc};

use bytes::Bytes;
use object_store::{ObjectStoreExt, PutPayload, memory::InMemory, path::Path};
use virgil_core::{
    artifacts::ArtifactStore,
    cache::ComponentCache,
    objects::{ContentDigest, ObjectRef},
    runtime::CompiledComponent,
};
use vworker::adapters::{
    MemoryComponentCache, MinioArtifactStore, MinioObjectStores, VactAbi, WasmtimeVactEngine,
};

struct Compiled(usize);

impl CompiledComponent for Compiled {
    fn estimated_bytes(&self) -> usize {
        self.0
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

#[tokio::test]
async fn memory_component_cache_round_trips_by_digest() -> anyhow::Result<()> {
    let cache = MemoryComponentCache::default();
    assert!(cache.get("abc").await?.is_none());

    cache.insert("abc".into(), Arc::new(Compiled(42))).await?;

    let cached = cache.get("abc").await?.expect("cached component");
    assert_eq!(cached.estimated_bytes(), 42);
    assert!(cached.as_any().downcast_ref::<Compiled>().is_some());
    Ok(())
}

#[tokio::test]
async fn memory_component_cache_rejects_an_empty_digest() {
    let cache = MemoryComponentCache::default();
    let error = cache
        .insert(String::new(), Arc::new(Compiled(1)))
        .await
        .expect_err("empty cache key must fail");
    assert!(error.to_string().contains("digest is empty"));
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
