use std::{path::Path, sync::Arc};

use async_trait::async_trait;
use bytes::Bytes;
use proto::{
    component::ComponentDescriptor,
    object::{ObjectRef, SignedObjectRef},
    work::{TypedObjectRef, WorkEnvelope},
};
use tokio::sync::mpsc;

use crate::CompiledComponent;

pub type BlobStream = mpsc::Receiver<anyhow::Result<Bytes>>;

#[async_trait]
pub trait BlobStore: Send + Sync {
    async fn open(&self, object: &ObjectRef) -> anyhow::Result<BlobStream>;
}

#[async_trait]
pub trait TrustVerifier: Send + Sync {
    async fn verify(&self, object: &SignedObjectRef) -> anyhow::Result<()>;
}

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
    pub allowed_host_capabilities: std::collections::BTreeSet<proto::component::HostCapability>,
}

#[async_trait]
pub trait ComponentEngine: Send + Sync {
    async fn compile(
        &self,
        descriptor: &ComponentDescriptor,
        wasm_path: &Path,
    ) -> anyhow::Result<Arc<dyn CompiledComponent>>;
    async fn execute(
        &self,
        component: Arc<dyn CompiledComponent>,
        envelope: &WorkEnvelope,
        policy: &ExecutionPolicy,
    ) -> anyhow::Result<ComponentOutput>;
}

#[async_trait]
pub trait Subsystem: Send + Sync {
    async fn authorize(
        &self,
        envelope: &WorkEnvelope,
        descriptor: &ComponentDescriptor,
        manifest_path: &Path,
    ) -> anyhow::Result<ExecutionPolicy>;
    async fn finalize(
        &self,
        envelope: &WorkEnvelope,
        output: ComponentOutput,
    ) -> anyhow::Result<()>;
}

#[derive(Debug, Clone)]
pub struct Delivery {
    pub token: String,
    pub envelope: WorkEnvelope,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FailureDisposition {
    Retry,
    DeadLetter,
}

#[async_trait]
pub trait WorkBus: Send + Sync {
    async fn receive(&self) -> anyhow::Result<Option<Delivery>>;
    async fn acknowledge(&self, token: &str) -> anyhow::Result<()>;
    async fn fail(
        &self,
        token: &str,
        disposition: FailureDisposition,
        reason: &str,
    ) -> anyhow::Result<()>;
}
