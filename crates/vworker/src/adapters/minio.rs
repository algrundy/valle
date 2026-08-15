use std::{collections::HashMap, sync::Arc};

use async_trait::async_trait;
use bytes::Bytes;
use object_store::{ObjectStore, ObjectStoreExt, aws::AmazonS3Builder, path::Path};
use sha2::{Digest as _, Sha256};
use virgil_core::{artifacts::ArtifactStore, objects::ObjectRef};

#[derive(Clone)]
pub struct MinioConnection {
    endpoint: String,
    region: String,
    access_key: String,
    secret_key: String,
    allow_http: bool,
}

impl MinioConnection {
    pub fn from_environment() -> anyhow::Result<Self> {
        Ok(Self {
            endpoint: required("MINIO_ENDPOINT")?,
            region: optional("MINIO_REGION", "us-east-1"),
            access_key: required("MINIO_ACCESS_KEY")?,
            secret_key: required("MINIO_SECRET_KEY")?,
            allow_http: boolean("MINIO_ALLOW_HTTP", false)?,
        })
    }

    /// Creates one long-lived object-store client for an exact bucket.
    pub fn bucket(&self, bucket: &str) -> anyhow::Result<Arc<dyn ObjectStore>> {
        let store = AmazonS3Builder::new()
            .with_endpoint(&self.endpoint)
            .with_bucket_name(bucket)
            .with_region(&self.region)
            .with_access_key_id(&self.access_key)
            .with_secret_access_key(&self.secret_key)
            .with_allow_http(self.allow_http)
            .with_virtual_hosted_style_request(false)
            .build()?;
        Ok(Arc::new(store))
    }
}

/// Exact `(store_id, bucket)` routing. Cross-tenant fallback is intentionally
/// impossible: an unregistered pair fails closed.
#[derive(Default)]
pub struct MinioObjectStores {
    stores: HashMap<(String, String), Arc<dyn ObjectStore>>,
}

impl MinioObjectStores {
    pub fn register(
        &mut self,
        store_id: impl Into<String>,
        bucket: impl Into<String>,
        store: Arc<dyn ObjectStore>,
    ) -> anyhow::Result<()> {
        let key = (store_id.into(), bucket.into());
        anyhow::ensure!(
            !key.0.is_empty() && !key.1.is_empty(),
            "empty object-store route"
        );
        anyhow::ensure!(
            self.stores.insert(key, store).is_none(),
            "duplicate object-store route"
        );
        Ok(())
    }

    fn resolve(&self, object: &ObjectRef) -> anyhow::Result<&Arc<dyn ObjectStore>> {
        self.stores
            .get(&(object.store_id().to_owned(), object.bucket().to_owned()))
            .ok_or_else(|| {
                anyhow::anyhow!(
                    "no object store registered for {}/{}",
                    object.store_id(),
                    object.bucket()
                )
            })
    }
}

pub struct MinioArtifactStore {
    routes: MinioObjectStores,
    maximum_object_bytes: u64,
}

impl MinioArtifactStore {
    pub fn new(routes: MinioObjectStores, maximum_object_bytes: u64) -> anyhow::Result<Self> {
        anyhow::ensure!(
            maximum_object_bytes > 0,
            "maximum object size must be positive"
        );
        Ok(Self {
            routes,
            maximum_object_bytes,
        })
    }
}

#[async_trait]
impl ArtifactStore for MinioArtifactStore {
    async fn read(&self, object: &ObjectRef) -> anyhow::Result<Bytes> {
        anyhow::ensure!(
            object.size_bytes() <= self.maximum_object_bytes,
            "object exceeds adapter limit"
        );
        let result = self
            .routes
            .resolve(object)?
            .get(&Path::parse(object.object_key())?)
            .await?;
        anyhow::ensure!(
            result.meta.size == object.size_bytes(),
            "object size does not match reference"
        );
        let bytes = result.bytes().await?;
        anyhow::ensure!(
            bytes.len() as u64 == object.size_bytes(),
            "downloaded object size changed"
        );
        let actual = match object.digest().algorithm() {
            virgil_core::objects::DigestAlgorithm::Blake3 => {
                blake3::hash(&bytes).to_hex().to_string()
            }
            virgil_core::objects::DigestAlgorithm::Sha256 => {
                format!("{:x}", Sha256::digest(&bytes))
            }
        };
        anyhow::ensure!(actual == object.digest().hex(), "object digest mismatch");
        Ok(bytes)
    }
}

fn required(name: &str) -> anyhow::Result<String> {
    let value = std::env::var(name).map_err(|_| anyhow::anyhow!("{name} is required"))?;
    anyhow::ensure!(!value.trim().is_empty(), "{name} cannot be empty");
    Ok(value)
}

fn optional(name: &str, default: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| default.to_owned())
}

fn boolean(name: &str, default: bool) -> anyhow::Result<bool> {
    match std::env::var(name) {
        Ok(value) => match value.trim().to_ascii_lowercase().as_str() {
            "true" | "1" | "yes" | "on" => Ok(true),
            "false" | "0" | "no" | "off" => Ok(false),
            _ => anyhow::bail!("{name} must be a boolean"),
        },
        Err(std::env::VarError::NotPresent) => Ok(default),
        Err(error) => Err(error.into()),
    }
}
