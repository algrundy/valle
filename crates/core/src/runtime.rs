use std::{any::Any, collections::BTreeMap, sync::Arc};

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

/// One verified invocation input paired with the contract the scheduler
/// authorized for it. Keeping these together prevents a runtime from having
/// to infer a contract from descriptor ordering.
#[derive(Debug, Clone)]
pub struct ComponentInput {
    pub contract: ContractId,
    pub artifact: VerifiedArtifact,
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
pub trait VactRuntime: Send + Sync {
    async fn compile(
        &self,
        descriptor: &ComponentDescriptor,
        component: &VerifiedArtifact,
        wit_contract: &VerifiedArtifact,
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
        job_id: &str,
        binding_id: &str,
        configuration: &BTreeMap<String, String>,
        inputs: &[ComponentInput],
        descriptor: &ComponentDescriptor,
        limits: &InvocationLimits,
        execution: &ExecutionContext,
    ) -> Result<Vec<ComponentOutput>, ComponentFailure>;

    /// Gracefully stops all resident component instances owned by this
    /// runtime. Callers invoke this only after in-flight jobs have drained.
    async fn shutdown(&self) -> Result<(), ComponentFailure>;
}
