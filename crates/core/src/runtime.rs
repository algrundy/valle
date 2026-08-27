use std::{any::Any, sync::Arc};

use async_trait::async_trait;
use bytes::Bytes;

use crate::{
    artifacts::VerifiedArtifact,
    components::{ComponentDescriptor, ContractId},
    context::ExecutionContext,
    jobs::InvocationLimits,
};

/// Runtime-owned compiled Vact state. Core keeps it opaque; the runtime that
/// creates it is also responsible for executing it.
pub type CompiledVactComponent = dyn Any + Send + Sync;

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
pub trait VactRuntime: Send + Sync {
    async fn compile(
        &self,
        descriptor: &ComponentDescriptor,
        component: &VerifiedArtifact,
    ) -> anyhow::Result<Arc<CompiledVactComponent>>;

    /// `limits` are the effective limits already computed by
    /// `ComponentBinding::authorize_descriptor` (the binding tightened, or
    /// left unchanged, by the descriptor's own defaults). The descriptor's
    /// `required_capabilities` — already validated a subset of the binding's
    /// grant — is the effective capability set for this invocation, so no
    /// separate capability parameter is needed here.
    async fn execute(
        &self,
        component: Arc<CompiledVactComponent>,
        inputs: &[VerifiedArtifact],
        descriptor: &ComponentDescriptor,
        limits: &InvocationLimits,
        execution: &ExecutionContext,
    ) -> Result<Vec<ComponentOutput>, ComponentFailure>;
}
