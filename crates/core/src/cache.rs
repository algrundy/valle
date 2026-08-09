use std::sync::Arc;

use async_trait::async_trait;

use crate::{artifacts::VerifiedArtifact, objects::ObjectRef, runtime::CompiledComponent};

#[async_trait]
pub trait ArtifactCache: Send + Sync {
    async fn get(&self, object: &ObjectRef) -> anyhow::Result<Option<VerifiedArtifact>>;
    async fn insert(&self, object: &ObjectRef, artifact: VerifiedArtifact) -> anyhow::Result<()>;
}

#[async_trait]
pub trait ComponentCache: Send + Sync {
    async fn get(&self, digest: &str) -> anyhow::Result<Option<Arc<dyn CompiledComponent>>>;
    async fn insert(
        &self,
        digest: String,
        component: Arc<dyn CompiledComponent>,
    ) -> anyhow::Result<()>;
}
