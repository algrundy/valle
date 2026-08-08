use std::{collections::BTreeMap, sync::Arc};

use async_trait::async_trait;
use chrono::Utc;
use tokio::sync::{mpsc, oneshot};

use crate::{
    ClaimResult, EnrichmentWork, Target, TargetState, TweakContext, WorkProgress, WorkStateStore,
};

const CHANNEL_CAPACITY: usize = 128;

#[derive(Clone)]
pub struct WorkStateActor {
    tx: mpsc::Sender<Command>,
}

struct Entry {
    work: Arc<EnrichmentWork>,
    progress: WorkProgress,
}

enum Command {
    Register(
        Arc<EnrichmentWork>,
        oneshot::Sender<anyhow::Result<WorkProgress>>,
    ),
    Claim(
        Arc<TweakContext>,
        String,
        Target,
        oneshot::Sender<anyhow::Result<ClaimResult>>,
    ),
    Set(
        Arc<TweakContext>,
        String,
        Target,
        TargetState,
        oneshot::Sender<anyhow::Result<()>>,
    ),
    Get(
        Arc<TweakContext>,
        String,
        oneshot::Sender<anyhow::Result<Option<WorkProgress>>>,
    ),
    Shutdown(oneshot::Sender<()>),
}

impl WorkStateActor {
    pub fn spawn() -> Self {
        let (tx, mut rx) = mpsc::channel(CHANNEL_CAPACITY);
        tokio::spawn(async move {
            let mut entries: BTreeMap<String, Entry> = BTreeMap::new();
            while let Some(command) = rx.recv().await {
                match command {
                    Command::Register(work, reply) => {
                        let key = work.context.state_key(&work.work_id);
                        let progress = entries
                            .entry(key)
                            .or_insert_with(|| Entry {
                                progress: WorkProgress {
                                    work_id: work.work_id.clone(),
                                    execution_id: work.context.execution().execution_id.clone(),
                                    analytics: if work.needs_analytics() {
                                        TargetState::Pending
                                    } else {
                                        TargetState::Complete
                                    },
                                    search: if work.needs_search() {
                                        TargetState::Pending
                                    } else {
                                        TargetState::Complete
                                    },
                                    updated_at: Utc::now(),
                                },
                                work,
                            })
                            .progress
                            .clone();
                        let _closed = reply.send(Ok(progress));
                    }
                    Command::Claim(context, id, target, reply) => {
                        let key = context.state_key(&id);
                        let result = entries
                            .get_mut(&key)
                            .ok_or_else(|| anyhow::anyhow!("unknown work in execution scope: {id}"))
                            .map(|entry| {
                                let state = target_state_mut(&mut entry.progress, target);
                                match *state {
                                    TargetState::Complete => ClaimResult::AlreadyComplete,
                                    TargetState::Running => ClaimResult::AlreadyRunning,
                                    TargetState::Pending | TargetState::Failed => {
                                        *state = TargetState::Running;
                                        entry.progress.updated_at = Utc::now();
                                        ClaimResult::Claimed
                                    }
                                }
                            });
                        let _closed = reply.send(result);
                    }
                    Command::Set(context, id, target, state, reply) => {
                        let key = context.state_key(&id);
                        let result = entries
                            .get_mut(&key)
                            .ok_or_else(|| anyhow::anyhow!("unknown work in execution scope: {id}"))
                            .map(|entry| {
                                *target_state_mut(&mut entry.progress, target) = state;
                                entry.progress.updated_at = Utc::now();
                            });
                        let _closed = reply.send(result);
                    }
                    Command::Get(context, id, reply) => {
                        let key = context.state_key(&id);
                        let _closed = reply.send(Ok(entries.get(&key).map(|entry| {
                            let _keep_work_alive = &entry.work;
                            entry.progress.clone()
                        })));
                    }
                    Command::Shutdown(reply) => {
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
            .send(Command::Shutdown(reply))
            .await
            .map_err(|_| anyhow::anyhow!("work-state actor already stopped"))?;
        response
            .await
            .map_err(|_| anyhow::anyhow!("work-state actor dropped shutdown response"))
    }

    async fn request<T>(
        &self,
        command: Command,
        response: oneshot::Receiver<anyhow::Result<T>>,
    ) -> anyhow::Result<T> {
        self.tx
            .send(command)
            .await
            .map_err(|_| anyhow::anyhow!("work-state actor stopped"))?;
        response
            .await
            .map_err(|_| anyhow::anyhow!("work-state actor dropped response"))?
    }
}

fn target_state_mut(progress: &mut WorkProgress, target: Target) -> &mut TargetState {
    match target {
        Target::Analytics => &mut progress.analytics,
        Target::Search => &mut progress.search,
    }
}

#[async_trait]
impl WorkStateStore for WorkStateActor {
    async fn register(&self, work: Arc<EnrichmentWork>) -> anyhow::Result<WorkProgress> {
        let (reply, response) = oneshot::channel();
        self.request(Command::Register(work, reply), response).await
    }
    async fn claim(
        &self,
        context: Arc<TweakContext>,
        id: &str,
        target: Target,
    ) -> anyhow::Result<ClaimResult> {
        let (reply, response) = oneshot::channel();
        self.request(
            Command::Claim(context, id.to_owned(), target, reply),
            response,
        )
        .await
    }
    async fn complete(
        &self,
        context: Arc<TweakContext>,
        id: &str,
        target: Target,
    ) -> anyhow::Result<()> {
        let (reply, response) = oneshot::channel();
        self.request(
            Command::Set(context, id.to_owned(), target, TargetState::Complete, reply),
            response,
        )
        .await
    }
    async fn fail(
        &self,
        context: Arc<TweakContext>,
        id: &str,
        target: Target,
    ) -> anyhow::Result<()> {
        let (reply, response) = oneshot::channel();
        self.request(
            Command::Set(context, id.to_owned(), target, TargetState::Failed, reply),
            response,
        )
        .await
    }
    async fn progress(
        &self,
        context: Arc<TweakContext>,
        id: &str,
    ) -> anyhow::Result<Option<WorkProgress>> {
        let (reply, response) = oneshot::channel();
        self.request(Command::Get(context, id.to_owned(), reply), response)
            .await
    }
}
