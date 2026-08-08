use std::sync::Arc;

use crate::{
    AnalyticsEngine, ClaimResult, EnrichmentWork, PrivateWork, PublicWork, SearchIndexer, Target,
    WorkProgress, WorkStateStore,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcessReport {
    pub progress: WorkProgress,
    pub analytics_error: Option<String>,
    pub search_error: Option<String>,
}

pub struct Tweak<S, A, I> {
    state: S,
    analytics: A,
    search: I,
}

impl<S, A, I> Tweak<S, A, I>
where
    S: WorkStateStore,
    A: AnalyticsEngine,
    I: SearchIndexer,
{
    pub fn new(state: S, analytics: A, search: I) -> Self {
        Self {
            state,
            analytics,
            search,
        }
    }

    pub async fn process(&self, work: Arc<EnrichmentWork>) -> anyhow::Result<ProcessReport> {
        validate_work(&work)?;
        self.state.register(Arc::clone(&work)).await?;
        let analytics_error = if work.needs_analytics() {
            self.run_analytics(Arc::clone(&work))
                .await
                .err()
                .map(|error| error.to_string())
        } else {
            None
        };
        let search_error = self
            .run_search(Arc::clone(&work))
            .await
            .err()
            .map(|error| error.to_string());
        let progress = self
            .state
            .progress(Arc::clone(&work.context), &work.work_id)
            .await?
            .ok_or_else(|| {
                anyhow::anyhow!("work disappeared after processing: {}", work.work_id)
            })?;
        Ok(ProcessReport {
            progress,
            analytics_error,
            search_error,
        })
    }

    async fn run_analytics(&self, work: Arc<EnrichmentWork>) -> anyhow::Result<()> {
        if self
            .state
            .claim(Arc::clone(&work.context), &work.work_id, Target::Analytics)
            .await?
            != ClaimResult::Claimed
        {
            return Ok(());
        }
        let result = match work.context.private_capability() {
            None => {
                self.analytics
                    .enrich_public(PublicWork(Arc::clone(&work)))
                    .await
            }
            Some(capability) => {
                self.analytics
                    .enrich_private(PrivateWork {
                        work: Arc::clone(&work),
                        capability: Arc::clone(capability),
                    })
                    .await
            }
        };
        match result {
            Ok(()) => {
                self.state
                    .complete(Arc::clone(&work.context), &work.work_id, Target::Analytics)
                    .await
            }
            Err(error) => {
                self.state
                    .fail(Arc::clone(&work.context), &work.work_id, Target::Analytics)
                    .await?;
                Err(error)
            }
        }
    }

    async fn run_search(&self, work: Arc<EnrichmentWork>) -> anyhow::Result<()> {
        if self
            .state
            .claim(Arc::clone(&work.context), &work.work_id, Target::Search)
            .await?
            != ClaimResult::Claimed
        {
            return Ok(());
        }
        let result = match work.context.private_capability() {
            None => {
                self.search
                    .index_public(PublicWork(Arc::clone(&work)))
                    .await
            }
            Some(capability) => {
                self.search
                    .index_private(PrivateWork {
                        work: Arc::clone(&work),
                        capability: Arc::clone(capability),
                    })
                    .await
            }
        };
        match result {
            Ok(()) => {
                self.state
                    .complete(Arc::clone(&work.context), &work.work_id, Target::Search)
                    .await
            }
            Err(error) => {
                self.state
                    .fail(Arc::clone(&work.context), &work.work_id, Target::Search)
                    .await?;
                Err(error)
            }
        }
    }
}

fn validate_work(work: &EnrichmentWork) -> anyhow::Result<()> {
    anyhow::ensure!(!work.work_id.trim().is_empty(), "work id is empty");
    anyhow::ensure!(
        !work.context.execution().execution_id.trim().is_empty(),
        "execution id is empty"
    );
    anyhow::ensure!(
        !work.context.execution().trace_id.trim().is_empty(),
        "trace id is empty"
    );
    Ok(())
}
