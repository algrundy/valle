use std::{any::Any, sync::Arc};

use async_trait::async_trait;
use bytes::Bytes;

use crate::{
    artifacts::VerifiedArtifact,
    components::{ComponentDescriptor, ContractId},
    context::ExecutionContext,
    jobs::InvocationLimits,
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

    /// `limits` are the effective limits already computed by
    /// `ComponentBinding::authorize_descriptor` (the binding tightened, or
    /// left unchanged, by the descriptor's own defaults). The descriptor's
    /// `required_capabilities` — already validated a subset of the binding's
    /// grant — is the effective capability set for this invocation, so no
    /// separate capability parameter is needed here.
    async fn execute(
        &self,
        component: Arc<dyn CompiledComponent>,
        inputs: &[VerifiedArtifact],
        descriptor: &ComponentDescriptor,
        limits: &InvocationLimits,
        execution: &ExecutionContext,
    ) -> Result<Vec<ComponentOutput>, ComponentFailure>;
}
