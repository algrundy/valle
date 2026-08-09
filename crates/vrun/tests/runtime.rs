use std::sync::Arc;

use vrun::{CompiledComponent, ModuleCache};

struct Compiled(usize);

impl CompiledComponent for Compiled {
    fn estimated_bytes(&self) -> usize {
        self.0
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
}

#[tokio::test]
async fn compiled_cache_reuses_entries_by_digest() -> anyhow::Result<()> {
    let cache = ModuleCache::spawn(128)?;
    cache
        .insert("digest-a".to_owned(), Arc::new(Compiled(64)))
        .await?;
    assert!(cache.get("digest-a").await?.is_some());
    Ok(())
}

#[tokio::test]
async fn compiled_cache_evicts_least_recently_used_entry() -> anyhow::Result<()> {
    let cache = ModuleCache::spawn(100)?;
    cache
        .insert("old".to_owned(), Arc::new(Compiled(60)))
        .await?;
    cache
        .insert("new".to_owned(), Arc::new(Compiled(60)))
        .await?;
    assert!(cache.get("old").await?.is_none());
    assert!(cache.get("new").await?.is_some());
    Ok(())
}
