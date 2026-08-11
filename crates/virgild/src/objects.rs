use std::sync::Arc;

use object_store::{
    ObjectStore, ObjectStoreExt, PutMode, PutOptions, PutPayload, aws::AmazonS3Builder, path::Path,
};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone)]
pub struct MinioConfig {
    pub endpoint: String,
    pub bucket: String,
    pub region: String,
    pub access_key: String,
    pub secret_key: String,
    pub allow_http: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImmutableObjectRef {
    pub key: String,
    pub blake3: String,
    pub size_bytes: u64,
    /// Tenant/workspace scope that is allowed to dereference this object.
    pub scope: String,
}

#[derive(Clone)]
pub struct ScopedObjectStore {
    store: Arc<dyn ObjectStore>,
}

impl ScopedObjectStore {
    pub fn minio(config: &MinioConfig) -> anyhow::Result<Self> {
        let store = AmazonS3Builder::new()
            .with_endpoint(&config.endpoint)
            .with_bucket_name(&config.bucket)
            .with_region(&config.region)
            .with_access_key_id(&config.access_key)
            .with_secret_access_key(&config.secret_key)
            .with_allow_http(config.allow_http)
            .with_virtual_hosted_style_request(false)
            .build()?;
        Ok(Self::new(Arc::new(store)))
    }

    pub fn new(store: Arc<dyn ObjectStore>) -> Self {
        Self { store }
    }

    pub async fn fetch(
        &self,
        reference: &ImmutableObjectRef,
        caller_scope: &str,
    ) -> anyhow::Result<Vec<u8>> {
        anyhow::ensure!(
            reference.scope == caller_scope,
            "object scope is not authorized for this caller"
        );
        let result = self
            .store
            .get(&Path::parse(&reference.key)?)
            .await
            .map_err(|error| {
                anyhow::anyhow!(
                    "immutable object `{}` was not found: {error}",
                    reference.key
                )
            })?;
        let bytes = result.bytes().await?;
        anyhow::ensure!(
            bytes.len() as u64 == reference.size_bytes,
            "immutable object size mismatch"
        );
        let actual = blake3::hash(&bytes).to_hex().to_string();
        anyhow::ensure!(
            actual == reference.blake3,
            "immutable object digest mismatch"
        );
        Ok(bytes.to_vec())
    }

    pub async fn fetch_json<T: DeserializeOwned>(
        &self,
        reference: &ImmutableObjectRef,
        caller_scope: &str,
    ) -> anyhow::Result<T> {
        Ok(serde_json::from_slice(
            &self.fetch(reference, caller_scope).await?,
        )?)
    }

    pub async fn publish_json<T: Serialize>(
        &self,
        prefix: &str,
        value: &T,
        scope: &str,
    ) -> anyhow::Result<ImmutableObjectRef> {
        let bytes = serde_json::to_vec(value)?;
        let digest = blake3::hash(&bytes).to_hex().to_string();
        let key = format!("{prefix}/blake3/{digest}.json");
        let result = self
            .store
            .put_opts(
                &Path::parse(&key)?,
                PutPayload::from(bytes.clone()),
                PutOptions {
                    mode: PutMode::Create,
                    ..Default::default()
                },
            )
            .await;
        match result {
            Ok(_) | Err(object_store::Error::AlreadyExists { .. }) => {}
            Err(error) => return Err(error.into()),
        }
        Ok(ImmutableObjectRef {
            key,
            blake3: digest,
            size_bytes: bytes.len() as u64,
            scope: scope.into(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use object_store::memory::InMemory;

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
}
