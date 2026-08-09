use async_trait::async_trait;
use proto::{
    tenant::context::ExecutionContext,
    work::{IdempotencyKey, TypedObjectRef},
};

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
