use async_trait::async_trait;
use proto::{
    tenant::context::ExecutionContext,
    work::{IdempotencyKey, TypedObjectRef},
};
use serde::Serialize;

use crate::ExtractionOutputPublisher;

#[derive(Debug, Default)]
pub struct StdoutOutputPublisher;

#[derive(Serialize)]
struct ExtractionOutputEvent<'a> {
    event: &'static str,
    execution: &'a ExecutionContext,
    idempotency_key: &'a IdempotencyKey,
    stage_id: &'a str,
    outputs: &'a [TypedObjectRef],
}

#[async_trait]
impl ExtractionOutputPublisher for StdoutOutputPublisher {
    async fn publish(
        &self,
        execution: &ExecutionContext,
        idempotency_key: &IdempotencyKey,
        stage_id: &str,
        outputs: Vec<TypedObjectRef>,
    ) -> anyhow::Result<()> {
        let event = ExtractionOutputEvent {
            event: "virgil.extract.output.v1",
            execution,
            idempotency_key,
            stage_id,
            outputs: &outputs,
        };
        println!("{}", serde_json::to_string(&event)?);
        Ok(())
    }
}
