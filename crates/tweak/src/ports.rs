use std::sync::Arc;

use async_trait::async_trait;

use crate::{
    ClaimResult, EnrichmentWork, PrivateWork, PublicWork, Target, TweakContext, WorkProgress,
};

#[async_trait]
pub trait AnalyticsEngine: Send + Sync {
    async fn enrich_public(&self, work: PublicWork) -> anyhow::Result<()>;
    async fn enrich_private(&self, work: PrivateWork) -> anyhow::Result<()>;
}

#[async_trait]
pub trait SearchIndexer: Send + Sync {
    async fn index_public(&self, work: PublicWork) -> anyhow::Result<()>;
    async fn index_private(&self, work: PrivateWork) -> anyhow::Result<()>;
}

#[async_trait]
pub trait WorkStateStore: Send + Sync {
    async fn register(&self, work: Arc<EnrichmentWork>) -> anyhow::Result<WorkProgress>;
    async fn claim(
        &self,
        context: Arc<TweakContext>,
        work_id: &str,
        target: Target,
    ) -> anyhow::Result<ClaimResult>;
    async fn complete(
        &self,
        context: Arc<TweakContext>,
        work_id: &str,
        target: Target,
    ) -> anyhow::Result<()>;
    async fn fail(
        &self,
        context: Arc<TweakContext>,
        work_id: &str,
        target: Target,
    ) -> anyhow::Result<()>;
    async fn progress(
        &self,
        context: Arc<TweakContext>,
        work_id: &str,
    ) -> anyhow::Result<Option<WorkProgress>>;
}
