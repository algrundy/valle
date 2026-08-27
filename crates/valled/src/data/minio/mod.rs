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
