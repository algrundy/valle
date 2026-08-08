use std::sync::Arc;

use crate::{
    AnalyticsEngine, ClaimResult, EnrichmentWork, PrivateWork, PublicWork, SearchIndexer, Target,
    WorkProgress, WorkScope, WorkStateStore,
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
        validate_scope(&work)?;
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
        let progress = self.state.progress(&work.work_id).await?.ok_or_else(|| {
            anyhow::anyhow!("work disappeared after processing: {}", work.work_id)
        })?;
        Ok(ProcessReport {
            progress,
            analytics_error,
            search_error,
        })
    }

    async fn run_analytics(&self, work: Arc<EnrichmentWork>) -> anyhow::Result<()> {
        if self.state.claim(&work.work_id, Target::Analytics).await? != ClaimResult::Claimed {
            return Ok(());
        }
        let result = match &work.scope {
            WorkScope::Public => {
                self.analytics
                    .enrich_public(PublicWork(Arc::clone(&work)))
                    .await
            }
            WorkScope::Private { capability } => {
                self.analytics
                    .enrich_private(PrivateWork {
                        work: Arc::clone(&work),
                        capability: Arc::clone(capability),
                    })
                    .await
            }
        };
        match result {
            Ok(()) => self.state.complete(&work.work_id, Target::Analytics).await,
            Err(error) => {
                self.state.fail(&work.work_id, Target::Analytics).await?;
                Err(error)
            }
        }
    }

    async fn run_search(&self, work: Arc<EnrichmentWork>) -> anyhow::Result<()> {
        if self.state.claim(&work.work_id, Target::Search).await? != ClaimResult::Claimed {
            return Ok(());
        }
        let result = match &work.scope {
            WorkScope::Public => {
                self.search
                    .index_public(PublicWork(Arc::clone(&work)))
                    .await
            }
            WorkScope::Private { capability } => {
                self.search
                    .index_private(PrivateWork {
                        work: Arc::clone(&work),
                        capability: Arc::clone(capability),
                    })
                    .await
            }
        };
        match result {
            Ok(()) => self.state.complete(&work.work_id, Target::Search).await,
            Err(error) => {
                self.state.fail(&work.work_id, Target::Search).await?;
                Err(error)
            }
        }
    }
}

fn validate_scope(work: &EnrichmentWork) -> anyhow::Result<()> {
    if let WorkScope::Private { capability } = &work.scope {
        anyhow::ensure!(
            !capability.tenant_id().as_str().is_empty(),
            "private capability has no tenant"
        );
    }
    Ok(())
}
