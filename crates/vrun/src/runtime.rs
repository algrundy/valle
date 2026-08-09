use std::sync::Arc;

use proto::{component::ComponentDescriptor, work::WorkEnvelope};
use vartifact::VerifiedArtifact;

use crate::{ComponentEngine, ComponentOutput, ExecutionPolicy, ModuleCache};

/// Thin runtime wrapper. It compiles or reuses an already verified component,
/// executes it under the supplied limits, and returns the component output.
pub struct Vrun {
    engine: Arc<dyn ComponentEngine>,
    modules: ModuleCache,
}

impl Vrun {
    pub fn new(engine: Arc<dyn ComponentEngine>, modules: ModuleCache) -> Self {
        Self { engine, modules }
    }

    pub async fn execute(
        &self,
        artifact: &VerifiedArtifact,
        inputs: &[VerifiedArtifact],
        descriptor: &ComponentDescriptor,
        envelope: &WorkEnvelope,
        policy: &ExecutionPolicy,
    ) -> anyhow::Result<ComponentOutput> {
        let cache_key = artifact.digest().value.as_str();
        let component = match self.modules.get(cache_key).await? {
            Some(component) => component,
            None => {
                let component = self.engine.compile(descriptor, artifact).await?;
                self.modules
                    .insert(cache_key.to_owned(), Arc::clone(&component))
                    .await?;
                component
            }
        };
        self.engine
            .execute(component, inputs, envelope, policy)
            .await
    }
}
