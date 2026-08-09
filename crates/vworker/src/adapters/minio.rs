use std::{collections::HashMap, sync::Arc};

use async_trait::async_trait;
use bytes::Bytes;
use object_store::{ObjectStore, ObjectStoreExt, path::Path};
use virgil_core::{artifacts::ArtifactStore, objects::ObjectRef};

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
                anyhow::bail!("SHA-256 verification adapter is not installed")
            }
        };
        anyhow::ensure!(actual == object.digest().hex(), "object digest mismatch");
        Ok(bytes)
    }
}
