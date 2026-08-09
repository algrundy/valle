use async_trait::async_trait;

use crate::Operation;

#[async_trait]
pub trait Backend: Send + Sync {
    async fn execute(&self, operation: Operation) -> anyhow::Result<serde_json::Value>;
}

/// Development backend that prints the typed operation instead of causing an
/// external side effect. This is the safe default until the Vact, virgild, and
/// vdeploy library/client adapters are connected.
#[derive(Debug, Default)]
pub struct EmitBackend;

#[async_trait]
impl Backend for EmitBackend {
    async fn execute(&self, operation: Operation) -> anyhow::Result<serde_json::Value> {
        Ok(serde_json::to_value(operation)?)
    }
}
