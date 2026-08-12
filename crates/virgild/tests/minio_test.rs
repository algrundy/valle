
use std::sync::Arc;

use object_store::{ObjectStoreExt, PutPayload, memory::InMemory, path::Path};
use virgild::data::minio::{ImmutableObjectRef, ScopedObjectStore};

async fn fixture(bytes: &[u8]) -> (ScopedObjectStore, ImmutableObjectRef) {
    let store = Arc::new(InMemory::new());
    store
        .put(
            &Path::from("manifests/demo.json"),
            PutPayload::from(bytes.to_vec()),
        )
        .await
        .unwrap();
    let reference = ImmutableObjectRef {
        key: "manifests/demo.json".into(),
        blake3: blake3::hash(bytes).to_hex().to_string(),
        size_bytes: bytes.len() as u64,
        scope: "tenant-a".into(),
    };
    (ScopedObjectStore::new(store), reference)
}

#[tokio::test]
async fn fetches_and_verifies_published_json() {
    let (store, reference) = fixture(br#"{"name":"demo"}"#).await;
    let value: serde_json::Value = store.fetch_json(&reference, "tenant-a").await.unwrap();
    assert_eq!(value["name"], "demo");
}

#[tokio::test]
async fn publishes_then_fetches_a_verified_virlang_manifest() -> anyhow::Result<()> {
    use virlang::{CompileOptions, LanguageProfile};
    let source = r#"
component demo.component {
 implements: virgil:vact@1.0.0
 version: 1.0.0
 abi: virgil:vact@1.0.0
 accepts: [document.raw]
 emits: [fact.candidate]
}
subsystem demo {
 version: 1.0.0
 document_types: [budget]
 external_inputs: [document.raw]
 external_outputs: [fact.candidate]
 lanes: [extract]
 scope: tenant
}
lane extract {
 subsystem: demo
 class: target
 engine: vact
 components: [demo.component@1.0.0]
 accepts: [document.raw]
 emits: [fact.candidate]
 minimum_replicas: 1
 maximum_replicas: 1
 concurrency: 1
 ordering: unordered
 audit_subject: virgil.audit.demo.extract
 audit_failure: required
}
"#;
    let manifest = virlang::compile(source, CompileOptions::system(LanguageProfile::Virgil))?;
    let store = ScopedObjectStore::new(Arc::new(InMemory::new()));
    let reference = store
        .publish_json("manifests", &manifest, "tenant-a")
        .await?;
    let fetched: virlang::VirlangManifest = store.fetch_json(&reference, "tenant-a").await?;
    assert_eq!(
        serde_json::to_value(fetched)?,
        serde_json::to_value(manifest)?
    );
    Ok(())
}

#[tokio::test]
async fn rejects_unknown_malformed_mismatched_and_wrong_scope() {
    let (store, reference) = fixture(b"not-json").await;
    let mut unknown = reference.clone();
    unknown.key = "missing.json".into();
    assert!(store.fetch(&unknown, "tenant-a").await.is_err());
    assert!(
        store
            .fetch_json::<serde_json::Value>(&reference, "tenant-a")
            .await
            .is_err()
    );
    let mut mismatch = reference.clone();
    mismatch.blake3 = "0".repeat(64);
    assert!(store.fetch(&mismatch, "tenant-a").await.is_err());
    assert!(store.fetch(&reference, "tenant-b").await.is_err());
}
