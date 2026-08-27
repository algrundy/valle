use std::{any::Any, sync::Arc};

use async_trait::async_trait;
use bytes::Bytes;

use crate::{
    artifacts::VerifiedArtifact,
    components::{ComponentDescriptor, ContractId},
    context::ExecutionContext,
    ecs::{CommandBuffer, SystemContract},
    jobs::{InvocationLimits, SystemRunJob},
};

/// Engine-owned executable state. Core treats it as opaque; the engine that
/// creates it is also responsible for interpreting it during execution.
pub type RuntimeComponent = dyn Any + Send + Sync;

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
    ) -> anyhow::Result<Arc<RuntimeComponent>>;

    /// `limits` are the effective limits already computed by
    /// `ComponentBinding::authorize_descriptor` (the binding tightened, or
    /// left unchanged, by the descriptor's own defaults). The descriptor's
    /// `required_capabilities` — already validated a subset of the binding's
    /// grant — is the effective capability set for this invocation, so no
    /// separate capability parameter is needed here.
    async fn execute(
        &self,
        component: Arc<RuntimeComponent>,
        inputs: &[VerifiedArtifact],
        descriptor: &ComponentDescriptor,
        limits: &InvocationLimits,
        execution: &ExecutionContext,
    ) -> Result<Vec<ComponentOutput>, ComponentFailure>;
}

/// ECS v3 execution boundary. The host resolves composition queries and owns
/// all state; the guest system sees a snapshot batch and can only propose a
/// command buffer for the host to validate and commit.
#[async_trait]
pub trait WasmSystemRuntime: Send + Sync {
    async fn execute_system(
        &self,
        compiled_system: Arc<RuntimeComponent>,
        contract: &SystemContract,
        run: &SystemRunJob,
        limits: &InvocationLimits,
    ) -> Result<CommandBuffer, ComponentFailure>;
}
