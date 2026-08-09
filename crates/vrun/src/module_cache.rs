use std::{any::Any, collections::BTreeMap, sync::Arc};

use tokio::sync::{mpsc, oneshot};

pub trait CompiledComponent: Send + Sync {
    fn estimated_bytes(&self) -> usize;
    fn as_any(&self) -> &dyn Any;
}

#[derive(Clone)]
pub struct ModuleCache {
    tx: mpsc::Sender<Command>,
}

struct Entry {
    component: Arc<dyn CompiledComponent>,
    last_use: u64,
    bytes: usize,
}
enum Command {
    Get(String, oneshot::Sender<Option<Arc<dyn CompiledComponent>>>),
    Insert(String, Arc<dyn CompiledComponent>, oneshot::Sender<()>),
}

impl ModuleCache {
    pub fn spawn(maximum_bytes: usize) -> anyhow::Result<Self> {
        anyhow::ensure!(maximum_bytes > 0, "module cache size must be positive");
        let (tx, mut rx) = mpsc::channel(128);
        tokio::spawn(async move {
            let mut entries = BTreeMap::<String, Entry>::new();
            let mut tick = 0u64;
            let mut total = 0usize;
            while let Some(command) = rx.recv().await {
                tick = tick.saturating_add(1);
                match command {
                    Command::Get(key, reply) => {
                        let value = entries.get_mut(&key).map(|entry| {
                            entry.last_use = tick;
                            Arc::clone(&entry.component)
                        });
                        let _closed = reply.send(value);
                    }
                    Command::Insert(key, component, reply) => {
                        let bytes = component.estimated_bytes();
                        if let Some(previous) = entries.remove(&key) {
                            total = total.saturating_sub(previous.bytes);
                        }
                        if bytes <= maximum_bytes {
                            total = total.saturating_add(bytes);
                            entries.insert(
                                key,
                                Entry {
                                    component,
                                    last_use: tick,
                                    bytes,
                                },
                            );
                        }
                        while total > maximum_bytes {
                            let oldest = entries
                                .iter()
                                .min_by_key(|(_, entry)| entry.last_use)
                                .map(|(key, _)| key.clone());
                            let Some(oldest) = oldest else {
                                break;
                            };
                            if let Some(removed) = entries.remove(&oldest) {
                                total = total.saturating_sub(removed.bytes);
                            }
                        }
                        let _closed = reply.send(());
                    }
                }
            }
        });
        Ok(Self { tx })
    }

    pub async fn get(&self, key: &str) -> anyhow::Result<Option<Arc<dyn CompiledComponent>>> {
        let (reply, response) = oneshot::channel();
        self.tx
            .send(Command::Get(key.to_owned(), reply))
            .await
            .map_err(|_| anyhow::anyhow!("module cache stopped"))?;
        response
            .await
            .map_err(|_| anyhow::anyhow!("module cache dropped response"))
    }

    pub async fn insert(
        &self,
        key: String,
        component: Arc<dyn CompiledComponent>,
    ) -> anyhow::Result<()> {
        let (reply, response) = oneshot::channel();
        self.tx
            .send(Command::Insert(key, component, reply))
            .await
            .map_err(|_| anyhow::anyhow!("module cache stopped"))?;
        response
            .await
            .map_err(|_| anyhow::anyhow!("module cache dropped response"))
    }
}
