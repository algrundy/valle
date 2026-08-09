use async_trait::async_trait;
use proto::{
    object::{ObjectRef, SignedObjectRef},
    tenant::context::ExecutionContext,
    work::{IdempotencyKey, TypedObjectRef, WorkEnvelope},
};
use vartifact::VerifiedArtifact;

#[async_trait]
pub trait ArtifactAccess: Send + Sync {
    /// Resolve and authorize signed control-plane material.
    async fn resolve_signed(&self, reference: &SignedObjectRef)
    -> anyhow::Result<VerifiedArtifact>;

    /// Resolve an immutable object whose containing signed descriptor was
    /// already authorized by `resolve_signed`.
    async fn resolve_object(&self, reference: &ObjectRef) -> anyhow::Result<VerifiedArtifact>;

    async fn read_bounded(
        &self,
        artifact: &VerifiedArtifact,
        maximum_bytes: u64,
    ) -> anyhow::Result<Vec<u8>>;
}

#[async_trait]
pub trait ExtractionOutputPublisher: Send + Sync {
    /// Must durably commit by idempotency key before returning success.
    async fn publish(
        &self,
        execution: &ExecutionContext,
        idempotency_key: &IdempotencyKey,
        stage_id: &str,
        outputs: Vec<TypedObjectRef>,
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
