use async_trait::async_trait;

use crate::jobs::{ResolvedJob, ResolvedStage};

#[async_trait]
pub trait ExecutionAuthorizer: Send + Sync {
    async fn authorize_job(&self, job: &ResolvedJob) -> anyhow::Result<()>;
    async fn authorize_stage(&self, job: &ResolvedJob, stage: &ResolvedStage)
    -> anyhow::Result<()>;
}
