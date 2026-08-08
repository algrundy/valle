use std::sync::Arc;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use proto::tenant::cand_po::CandidatePartitionObject;

use crate::{
    CandidateSet, CraftContext, DerivationPlan, ExecutionReceipt, ExpirationWork,
    FactBatchCommit, PrivateDerivationRequest, PrivateStorageCapability, PublicDerivationRequest,
    TweakWorkItem,
};

#[async_trait]
pub trait CandidateCatalog: Send + Sync {
    async fn put(&self, set: Arc<CandidateSet>) -> anyhow::Result<()>;
    async fn get(
        &self,
        context: &CraftContext,
        id: &str,
    ) -> anyhow::Result<Option<Arc<CandidateSet>>>;
}

#[async_trait]
pub trait PlanProvider: Send + Sync {
    async fn get(&self, plan_id: &str, revision: u32) -> anyhow::Result<Arc<DerivationPlan>>;
}

#[async_trait]
pub trait DerivationEngine: Send + Sync {
    async fn execute_public(
        &self,
        request: PublicDerivationRequest,
    ) -> anyhow::Result<ExecutionReceipt>;
    async fn execute_private(
        &self,
        request: PrivateDerivationRequest,
    ) -> anyhow::Result<ExecutionReceipt>;
}

#[async_trait]
pub trait FinalizationStore: Send + Sync {
    async fn commit(
        &self,
        context: &CraftContext,
        run_id: &str,
    ) -> anyhow::Result<Option<Arc<FactBatchCommit>>>;
    async fn finalize(
        &self,
        commit: Arc<FactBatchCommit>,
        tweak: TweakWorkItem,
        retain_until: DateTime<Utc>,
    ) -> anyhow::Result<()>;
    async fn due(&self, now: DateTime<Utc>) -> anyhow::Result<Vec<ExpirationWork>>;
    async fn mark_expired(
        &self,
        context: &CraftContext,
        candidate_set_id: &str,
    ) -> anyhow::Result<()>;
}

#[async_trait]
pub trait CandidateObjectStore: Send + Sync {
    async fn delete_public(&self, objects: Arc<[CandidatePartitionObject]>) -> anyhow::Result<()>;
    async fn delete_private(
        &self,
        capability: Arc<PrivateStorageCapability>,
        objects: Arc<[CandidatePartitionObject]>,
    ) -> anyhow::Result<()>;
}
