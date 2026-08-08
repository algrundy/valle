use std::{collections::BTreeMap, sync::Arc};

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use tokio::sync::{mpsc, oneshot};

use crate::{
    CandidateCatalog, CandidateSet, DerivationScope, ExpirationWork, FactBatchCommit,
    FinalizationStore, TweakWorkItem,
};

const CHANNEL_CAPACITY: usize = 128;

#[derive(Clone)]
pub struct CandidateCatalogActor {
    tx: mpsc::Sender<CandidateCommand>,
}

enum CandidateCommand {
    Put(Arc<CandidateSet>, oneshot::Sender<anyhow::Result<()>>),
    Get(
        DerivationScope,
        String,
        oneshot::Sender<anyhow::Result<Option<Arc<CandidateSet>>>>,
    ),
    Shutdown(oneshot::Sender<()>),
}

impl CandidateCatalogActor {
    pub fn spawn() -> Self {
        let (tx, mut rx) = mpsc::channel(CHANNEL_CAPACITY);
        tokio::spawn(async move {
            let mut sets: BTreeMap<String, Arc<CandidateSet>> = BTreeMap::new();
            while let Some(command) = rx.recv().await {
                match command {
                    CandidateCommand::Put(set, reply) => {
                        let result = set.validate().and_then(|()| {
                            let key = scoped_key(&set.scope, &set.candidate_set_id);
                            if sets.contains_key(&key) {
                                anyhow::bail!(
                                    "candidate set already exists: {}",
                                    set.candidate_set_id
                                )
                            }
                            sets.insert(key, set);
                            Ok(())
                        });
                        let _reply_closed = reply.send(result);
                    }
                    CandidateCommand::Get(scope, id, reply) => {
                        let value = sets.get(&scoped_key(&scope, &id)).cloned();
                        let _reply_closed = reply.send(Ok(value));
                    }
                    CandidateCommand::Shutdown(reply) => {
                        let _reply_closed = reply.send(());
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
            .map_err(|_| anyhow::anyhow!("candidate catalog actor already stopped"))?;
        response
            .await
            .map_err(|_| anyhow::anyhow!("candidate catalog stopped before acknowledging shutdown"))
    }
}

#[async_trait]
impl CandidateCatalog for CandidateCatalogActor {
    async fn put(&self, set: Arc<CandidateSet>) -> anyhow::Result<()> {
        let (reply, response) = oneshot::channel();
        self.tx
            .send(CandidateCommand::Put(set, reply))
            .await
            .map_err(|_| anyhow::anyhow!("candidate catalog actor stopped"))?;
        response
            .await
            .map_err(|_| anyhow::anyhow!("candidate catalog dropped response"))?
    }

    async fn get(
        &self,
        scope: &DerivationScope,
        id: &str,
    ) -> anyhow::Result<Option<Arc<CandidateSet>>> {
        let (reply, response) = oneshot::channel();
        self.tx
            .send(CandidateCommand::Get(scope.clone(), id.to_owned(), reply))
            .await
            .map_err(|_| anyhow::anyhow!("candidate catalog actor stopped"))?;
        response
            .await
            .map_err(|_| anyhow::anyhow!("candidate catalog dropped response"))?
    }
}

#[derive(Clone)]
pub struct FinalizationActor {
    tx: mpsc::Sender<FinalizationCommand>,
}

struct RetentionState {
    scope: DerivationScope,
    candidate_set_id: String,
    expires_at: DateTime<Utc>,
    expired: bool,
}

enum FinalizationCommand {
    Get(
        DerivationScope,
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
    MarkExpired(DerivationScope, String, oneshot::Sender<anyhow::Result<()>>),
}

impl FinalizationActor {
    pub fn spawn() -> Self {
        let (tx, mut rx) = mpsc::channel(CHANNEL_CAPACITY);
        tokio::spawn(async move {
            let mut commits: BTreeMap<String, Arc<FactBatchCommit>> = BTreeMap::new();
            let mut outbox: Vec<TweakWorkItem> = Vec::new();
            let mut retention: BTreeMap<String, RetentionState> = BTreeMap::new();
            while let Some(command) = rx.recv().await {
                match command {
                    FinalizationCommand::Get(scope, id, reply) => {
                        let value = commits
                            .get(&id)
                            .filter(|commit| commit.scope == scope)
                            .cloned();
                        let _reply_closed = reply.send(Ok(value));
                    }
                    FinalizationCommand::Finalize(commit, tweak, until, reply) => {
                        let result = if commits.contains_key(&commit.run_id) {
                            Err(anyhow::anyhow!("run already committed: {}", commit.run_id))
                        } else {
                            for id in commit.candidate_set_ids.iter() {
                                retention.insert(
                                    scoped_key(&commit.scope, id),
                                    RetentionState {
                                        scope: commit.scope.clone(),
                                        candidate_set_id: id.clone(),
                                        expires_at: until,
                                        expired: false,
                                    },
                                );
                            }
                            commits.insert(commit.run_id.clone(), commit);
                            outbox.push(tweak);
                            Ok(())
                        };
                        let _reply_closed = reply.send(result);
                    }
                    FinalizationCommand::Due(now, reply) => {
                        let due = retention
                            .iter()
                            .filter(|(_, state)| !state.expired && state.expires_at <= now)
                            .map(|(_, state)| ExpirationWork {
                                candidate_set_id: state.candidate_set_id.clone(),
                                scope: state.scope.clone(),
                                expires_at: state.expires_at,
                            })
                            .collect();
                        let _reply_closed = reply.send(Ok(due));
                    }
                    FinalizationCommand::MarkExpired(scope, id, reply) => {
                        let result = retention
                            .get_mut(&scoped_key(&scope, &id))
                            .ok_or_else(|| anyhow::anyhow!("unknown retention record: {id}"))
                            .and_then(|state| {
                                anyhow::ensure!(state.scope == scope, "retention scope mismatch");
                                state.expired = true;
                                Ok(())
                            });
                        let _reply_closed = reply.send(result);
                    }
                }
            }
        });
        Self { tx }
    }
}

fn scoped_key(scope: &DerivationScope, id: &str) -> String {
    match scope {
        DerivationScope::Public => format!("public:{id}"),
        DerivationScope::Private { capability } => {
            format!("private:{}:{id}", capability.tenant_id().as_str())
        }
    }
}

#[async_trait]
impl FinalizationStore for FinalizationActor {
    async fn commit(
        &self,
        scope: &DerivationScope,
        run_id: &str,
    ) -> anyhow::Result<Option<Arc<FactBatchCommit>>> {
        let (reply, response) = oneshot::channel();
        self.tx
            .send(FinalizationCommand::Get(
                scope.clone(),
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

    async fn mark_expired(&self, scope: &DerivationScope, id: &str) -> anyhow::Result<()> {
        let (reply, response) = oneshot::channel();
        self.tx
            .send(FinalizationCommand::MarkExpired(
                scope.clone(),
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
