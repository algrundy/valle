use std::{any::Any, sync::Arc};

use async_trait::async_trait;
use bytes::Bytes;

use crate::{
    artifacts::VerifiedArtifact,
    components::{ComponentDescriptor, ContractId},
    context::ExecutionContext,
    jobs::ResolvedStage,
};

pub trait CompiledComponent: Send + Sync {
    fn estimated_bytes(&self) -> usize;
    fn as_any(&self) -> &dyn Any;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComponentOutput {
    pub contract: ContractId,
    pub bytes: Bytes,
    pub emitted_records: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComponentFailure {
    pub code: String,
    pub message: String,
    pub retryable: bool,
}

#[async_trait]
pub trait ComponentEngine: Send + Sync {
    async fn compile(
        &self,
        descriptor: &ComponentDescriptor,
        component: &VerifiedArtifact,
    ) -> anyhow::Result<Arc<dyn CompiledComponent>>;

    async fn execute(
        &self,
        component: Arc<dyn CompiledComponent>,
        inputs: &[VerifiedArtifact],
        stage: &ResolvedStage,
        execution: &ExecutionContext,
    ) -> Result<Vec<ComponentOutput>, ComponentFailure>;
}
