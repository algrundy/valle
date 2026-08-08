use std::{collections::BTreeMap, sync::Arc};

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use tokio::sync::{mpsc, oneshot};

use crate::{
    CandidateCatalog, CandidateSet, CraftContext, ExpirationWork, FactBatchCommit,
    FinalizationStore, TweakWorkItem,
};

const CAPACITY: usize = 128;

#[derive(Clone)]
pub struct CandidateCatalogActor {
    tx: mpsc::Sender<CandidateCommand>,
}

enum CandidateCommand {
    Put(Arc<CandidateSet>, oneshot::Sender<anyhow::Result<()>>),
    Get(
        Arc<CraftContext>,
        String,
        oneshot::Sender<anyhow::Result<Option<Arc<CandidateSet>>>>,
    ),
    Shutdown(oneshot::Sender<()>),
}

impl CandidateCatalogActor {
    pub fn spawn() -> Self {
        let (tx, mut rx) = mpsc::channel(CAPACITY);
        tokio::spawn(async move {
            let mut sets: BTreeMap<String, Arc<CandidateSet>> = BTreeMap::new();
            while let Some(command) = rx.recv().await {
                match command {
                    CandidateCommand::Put(set, reply) => {
                        let result = set.validate().and_then(|()| {
                            let key = scoped_key(&set.context, &set.candidate_context.candidate_set_id);
                            anyhow::ensure!(
                                !sets.contains_key(&key),
                                "candidate set already exists in context: {}",
                                set.candidate_context.candidate_set_id
                            );
                            sets.insert(key, set);
                            Ok(())
                        });
                        let _closed = reply.send(result);
                    }
                    CandidateCommand::Get(context, id, reply) => {
                        let _closed = reply.send(Ok(sets.get(&scoped_key(&context, &id)).cloned()));
                    }
                    CandidateCommand::Shutdown(reply) => {
                        let _closed = reply.send(());
                        break;
                    }
                }
            }
        });
        Self { tx }
    }

    pub async fn shutdown(&self) -> anyhow::Result<()> {
        let (reply, response) = oneshot::channel();
        self.tx
            .send(CandidateCommand::Shutdown(reply))
            .await
            .map_err(|_| anyhow::anyhow!("candidate actor already stopped"))?;
        response
            .await
            .map_err(|_| anyhow::anyhow!("candidate actor dropped shutdown response"))
    }
}

#[async_trait]
impl CandidateCatalog for CandidateCatalogActor {
    async fn put(&self, set: Arc<CandidateSet>) -> anyhow::Result<()> {
        let (reply, response) = oneshot::channel();
        self.tx
            .send(CandidateCommand::Put(set, reply))
            .await
            .map_err(|_| anyhow::anyhow!("candidate actor stopped"))?;
        response
            .await
            .map_err(|_| anyhow::anyhow!("candidate actor dropped response"))?
    }

    async fn get(
        &self,
        context: &CraftContext,
        id: &str,
    ) -> anyhow::Result<Option<Arc<CandidateSet>>> {
        let (reply, response) = oneshot::channel();
        self.tx
            .send(CandidateCommand::Get(
                Arc::new(context.clone()),
                id.to_owned(),
                reply,
            ))
            .await
            .map_err(|_| anyhow::anyhow!("candidate actor stopped"))?;
        response
            .await
            .map_err(|_| anyhow::anyhow!("candidate actor dropped response"))?
    }
}

#[derive(Clone)]
pub struct FinalizationActor {
    tx: mpsc::Sender<FinalizationCommand>,
}

struct Retention {
    candidate_set_id: String,
    context: Arc<CraftContext>,
    expires_at: DateTime<Utc>,
    expired: bool,
}

enum FinalizationCommand {
    Get(
        Arc<CraftContext>,
        String,
        oneshot::Sender<anyhow::Result<Option<Arc<FactBatchCommit>>>>,
    ),
    Finalize(
        Arc<FactBatchCommit>,
        TweakWorkItem,
        DateTime<Utc>,
        oneshot::Sender<anyhow::Result<()>>,
    ),
    Due(
        DateTime<Utc>,
        oneshot::Sender<anyhow::Result<Vec<ExpirationWork>>>,
    ),
    MarkExpired(
        Arc<CraftContext>,
        String,
        oneshot::Sender<anyhow::Result<()>>,
    ),
    Shutdown(oneshot::Sender<()>),
}

impl FinalizationActor {
    pub fn spawn() -> Self {
        let (tx, mut rx) = mpsc::channel(CAPACITY);
        tokio::spawn(async move {
            let mut commits: BTreeMap<String, Arc<FactBatchCommit>> = BTreeMap::new();
            let mut outbox: Vec<TweakWorkItem> = Vec::new();
            let mut retention: BTreeMap<String, Retention> = BTreeMap::new();
            while let Some(command) = rx.recv().await {
                match command {
                    FinalizationCommand::Get(context, run_id, reply) => {
                        let value = commits
                            .get(&run_id)
                            .filter(|commit| commit.context == context)
                            .cloned();
                        let _closed = reply.send(Ok(value));
                    }
                    FinalizationCommand::Finalize(commit, tweak, expires_at, reply) => {
                        let result = if commits.contains_key(&commit.run_id) {
                            Err(anyhow::anyhow!("run already committed: {}", commit.run_id))
                        } else {
                            for id in commit.candidate_set_ids.iter() {
                                retention.insert(
                                    scoped_key(&commit.context, id),
                                    Retention {
                                        candidate_set_id: id.clone(),
                                        context: Arc::clone(&commit.context),
                                        expires_at,
                                        expired: false,
                                    },
                                );
                            }
                            commits.insert(commit.run_id.clone(), commit);
                            outbox.push(tweak);
                            Ok(())
                        };
                        let _closed = reply.send(result);
                    }
                    FinalizationCommand::Due(now, reply) => {
                        let due = retention
                            .values()
                            .filter(|item| !item.expired && item.expires_at <= now)
                            .map(|item| ExpirationWork {
                                candidate_set_id: item.candidate_set_id.clone(),
                                context: Arc::clone(&item.context),
                                expires_at: item.expires_at,
                            })
                            .collect();
                        let _closed = reply.send(Ok(due));
                    }
                    FinalizationCommand::MarkExpired(context, id, reply) => {
                        let result = retention
                            .get_mut(&scoped_key(&context, &id))
                            .ok_or_else(|| anyhow::anyhow!("unknown retention record: {id}"))
                            .map(|item| item.expired = true);
                        let _closed = reply.send(result);
                    }
                    FinalizationCommand::Shutdown(reply) => {
                        let _closed = reply.send(());
                        break;
                    }
                }
            }
        });
        Self { tx }
    }

    pub async fn shutdown(&self) -> anyhow::Result<()> {
        let (reply, response) = oneshot::channel();
        self.tx
            .send(FinalizationCommand::Shutdown(reply))
            .await
            .map_err(|_| anyhow::anyhow!("finalization actor already stopped"))?;
        response
            .await
            .map_err(|_| anyhow::anyhow!("finalization actor dropped shutdown response"))
    }
}

#[async_trait]
impl FinalizationStore for FinalizationActor {
    async fn commit(
        &self,
        context: &CraftContext,
        run_id: &str,
    ) -> anyhow::Result<Option<Arc<FactBatchCommit>>> {
        let (reply, response) = oneshot::channel();
        self.tx
            .send(FinalizationCommand::Get(
                Arc::new(context.clone()),
                run_id.to_owned(),
                reply,
            ))
            .await
            .map_err(|_| anyhow::anyhow!("finalization actor stopped"))?;
        response
            .await
            .map_err(|_| anyhow::anyhow!("finalization actor dropped response"))?
    }

    async fn finalize(
        &self,
        commit: Arc<FactBatchCommit>,
        tweak: TweakWorkItem,
        until: DateTime<Utc>,
    ) -> anyhow::Result<()> {
        let (reply, response) = oneshot::channel();
        self.tx
            .send(FinalizationCommand::Finalize(commit, tweak, until, reply))
            .await
            .map_err(|_| anyhow::anyhow!("finalization actor stopped"))?;
        response
            .await
            .map_err(|_| anyhow::anyhow!("finalization actor dropped response"))?
    }

    async fn due(&self, now: DateTime<Utc>) -> anyhow::Result<Vec<ExpirationWork>> {
        let (reply, response) = oneshot::channel();
        self.tx
            .send(FinalizationCommand::Due(now, reply))
            .await
            .map_err(|_| anyhow::anyhow!("finalization actor stopped"))?;
        response
            .await
            .map_err(|_| anyhow::anyhow!("finalization actor dropped response"))?
    }

    async fn mark_expired(&self, context: &CraftContext, id: &str) -> anyhow::Result<()> {
        let (reply, response) = oneshot::channel();
        self.tx
            .send(FinalizationCommand::MarkExpired(
                Arc::new(context.clone()),
                id.to_owned(),
                reply,
            ))
            .await
            .map_err(|_| anyhow::anyhow!("finalization actor stopped"))?;
        response
            .await
            .map_err(|_| anyhow::anyhow!("finalization actor dropped response"))?
    }
}

fn scoped_key(context: &CraftContext, id: &str) -> String {
    format!("{}:{id}", context.scope_key())
}
