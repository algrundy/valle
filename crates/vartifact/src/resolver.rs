use std::sync::Arc;

use crate::{
    ArtifactAuthorizer, ArtifactCache, ArtifactError, ArtifactPolicy, ArtifactReference,
    ArtifactSource, VerifiedArtifact,
};

pub struct ArtifactResolver {
    source: Arc<dyn ArtifactSource>,
    authorizer: Arc<dyn ArtifactAuthorizer>,
    cache: ArtifactCache,
    policy: ArtifactPolicy,
}

impl ArtifactResolver {
    pub fn new(
        source: Arc<dyn ArtifactSource>,
        authorizer: Arc<dyn ArtifactAuthorizer>,
        cache: ArtifactCache,
        policy: ArtifactPolicy,
    ) -> Self {
        Self {
            source,
            authorizer,
            cache,
            policy,
        }
    }

    pub async fn resolve(
        &self,
        reference: &ArtifactReference,
    ) -> Result<VerifiedArtifact, ArtifactError> {
        self.policy.validate(reference)?;
        self.authorizer.authorize(reference).await?;
        self.cache
            .materialize(self.source.as_ref(), &self.policy, reference)
            .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ContentDigest, DevelopmentAllowUnsigned, ObjectStoreSource};
    use bytes::Bytes;
    use object_store::{ObjectStore, ObjectStoreExt, memory::InMemory, path::Path};
    use tempfile::tempdir;

    fn reference(bytes: &[u8]) -> ArtifactReference {
        ArtifactReference {
            bucket: "components".to_owned(),
            key: "objects/blake3/component.wasm".to_owned(),
            digest: ContentDigest {
                algorithm: "blake3".to_owned(),
                value: blake3::hash(bytes).to_hex().to_string(),
            },
            size_bytes: bytes.len() as u64,
            authorization: Vec::new(),
        }
    }

    #[tokio::test]
    async fn retrieves_verifies_and_reuses_cache() -> Result<(), Box<dyn std::error::Error>> {
        let bytes = Bytes::from_static(b"component-model-bytes");
        let reference = reference(&bytes);
        let store: Arc<dyn ObjectStore> = Arc::new(InMemory::new());
        store
            .put(&Path::parse(&reference.key)?, bytes.into())
            .await?;
        let directory = tempdir()?;
        let resolver = ArtifactResolver::new(
            Arc::new(ObjectStoreSource::new(Arc::clone(&store))),
            Arc::new(DevelopmentAllowUnsigned),
            ArtifactCache::new(directory.path()),
            ArtifactPolicy::new(["components".to_owned()], 1024)?,
        );

        let first = resolver.resolve(&reference).await?;
        store.delete(&Path::parse(&reference.key)?).await?;
        let cached = resolver.resolve(&reference).await?;
        assert_eq!(first.path(), cached.path());
        assert_eq!(
            tokio::fs::read(cached.path()).await?,
            b"component-model-bytes"
        );
        Ok(())
    }

    #[tokio::test]
    async fn rejects_digest_mismatch_without_populating_cache()
    -> Result<(), Box<dyn std::error::Error>> {
        let expected = b"expected";
        let reference = reference(expected);
        let store: Arc<dyn ObjectStore> = Arc::new(InMemory::new());
        store
            .put(
                &Path::parse(&reference.key)?,
                Bytes::from_static(b"tampered").into(),
            )
            .await?;
        let directory = tempdir()?;
        let resolver = ArtifactResolver::new(
            Arc::new(ObjectStoreSource::new(store)),
            Arc::new(DevelopmentAllowUnsigned),
            ArtifactCache::new(directory.path()),
            ArtifactPolicy::new(["components".to_owned()], 1024)?,
        );
        assert!(resolver.resolve(&reference).await.is_err());
        assert!(
            !directory
                .path()
                .join("blake3")
                .join(format!("{}.wasm", reference.digest.value))
                .exists()
        );
        Ok(())
    }
}
