use std::{collections::HashMap, sync::Arc};

use async_trait::async_trait;
use tokio::sync::RwLock;
use virgil_core::{cache::ComponentCache, runtime::CompiledComponent};

#[derive(Default)]
pub struct MemoryComponentCache {
    entries: RwLock<HashMap<String, Arc<dyn CompiledComponent>>>,
}

#[async_trait]
impl ComponentCache for MemoryComponentCache {
    async fn get(&self, digest: &str) -> anyhow::Result<Option<Arc<dyn CompiledComponent>>> {
        Ok(self.entries.read().await.get(digest).cloned())
    }

    async fn insert(
        &self,
        digest: String,
        component: Arc<dyn CompiledComponent>,
    ) -> anyhow::Result<()> {
        anyhow::ensure!(!digest.is_empty(), "component cache digest is empty");
        self.entries.write().await.insert(digest, component);
        Ok(())
    }
}
