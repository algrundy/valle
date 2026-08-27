use std::{collections::HashMap, sync::Arc};

use valle_core::runtime::CompiledVactComponent;

pub(crate) struct CompiledComponentCache {
    maximum_bytes: u64,
    bytes: u64,
    clock: u64,
    entries: HashMap<String, Entry>,
}

struct Entry {
    component: Arc<CompiledVactComponent>,
    weight_bytes: u64,
    last_used: u64,
}

impl CompiledComponentCache {
    pub(crate) fn new(maximum_bytes: u64) -> Self {
        Self {
            maximum_bytes,
            bytes: 0,
            clock: 0,
            entries: HashMap::new(),
        }
    }

    pub(crate) fn get(&mut self, digest: &str) -> Option<Arc<CompiledVactComponent>> {
        self.clock = self.clock.saturating_add(1);
        let entry = self.entries.get_mut(digest)?;
        entry.last_used = self.clock;
        Some(Arc::clone(&entry.component))
    }

    /// Uses the immutable component artifact size as a deterministic cache
    /// weight. Engines may keep extra executable memory, but this still makes
    /// the configured plan limit enforceable instead of leaving an unbounded
    /// process-lifetime map.
    pub(crate) fn insert(
        &mut self,
        digest: String,
        weight_bytes: u64,
        component: Arc<CompiledVactComponent>,
    ) -> bool {
        if weight_bytes == 0 || weight_bytes > self.maximum_bytes {
            return false;
        }
        self.clock = self.clock.saturating_add(1);
        while self.bytes.saturating_add(weight_bytes) > self.maximum_bytes {
            let Some(oldest) = self
                .entries
                .iter()
                .min_by_key(|(_, entry)| entry.last_used)
                .map(|(digest, _)| digest.clone())
            else {
                return false;
            };
            let removed = self.entries.remove(&oldest).expect("selected cache entry");
            self.bytes = self.bytes.saturating_sub(removed.weight_bytes);
        }
        if let Some(replaced) = self.entries.insert(
            digest,
            Entry {
                component,
                weight_bytes,
                last_used: self.clock,
            },
        ) {
            self.bytes = self.bytes.saturating_sub(replaced.weight_bytes);
        }
        self.bytes = self.bytes.saturating_add(weight_bytes);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Compiled(u8);

    #[test]
    fn evicts_the_least_recently_used_component_to_hold_the_limit() {
        let mut cache = CompiledComponentCache::new(10);
        assert!(cache.insert("a".into(), 6, Arc::new(Compiled(1))));
        assert!(cache.insert("b".into(), 4, Arc::new(Compiled(2))));
        assert!(cache.get("a").is_some());
        assert!(cache.insert("c".into(), 4, Arc::new(Compiled(3))));
        assert!(cache.get("a").is_some());
        assert!(cache.get("b").is_none());
        let c = cache.get("c").expect("component c");
        assert_eq!(c.downcast_ref::<Compiled>().expect("compiled type").0, 3);
    }
}
