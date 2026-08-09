use std::{collections::BTreeSet, sync::Arc};

use async_trait::async_trait;
use proto::{
    component::{ComponentDescriptor, HostCapability},
    work::{TypedObjectRef, WorkEnvelope},
};
use vartifact::VerifiedArtifact;

use crate::CompiledComponent;

#[derive(Debug, Clone)]
pub struct ComponentOutput {
    pub objects: Vec<TypedObjectRef>,
    pub emitted_records: u64,
}

#[derive(Debug, Clone)]
pub struct ExecutionPolicy {
    pub maximum_memory_bytes: u64,
    pub maximum_fuel: u64,
    pub timeout_ms: u64,
    pub maximum_output_bytes: u64,
    pub allowed_host_capabilities: BTreeSet<HostCapability>,
}

/// The Wasmtime-specific implementation behind the small Vrun facade.
#[async_trait]
pub trait ComponentEngine: Send + Sync {
    async fn compile(
        &self,
        descriptor: &ComponentDescriptor,
        artifact: &VerifiedArtifact,
    ) -> anyhow::Result<Arc<dyn CompiledComponent>>;

    async fn execute(
        &self,
        component: Arc<dyn CompiledComponent>,
        inputs: &[VerifiedArtifact],
        envelope: &WorkEnvelope,
        policy: &ExecutionPolicy,
    ) -> anyhow::Result<ComponentOutput>;
}
