use std::sync::Arc;

use async_trait::async_trait;
use proto::{component::ComponentDescriptor, work::WorkEnvelope};
use vartifact::VerifiedArtifact;
use vrun::{CompiledComponent, ComponentEngine, ComponentOutput, ExecutionPolicy};

/// Diagnostic engine that proves dispatch and verified artifact retrieval
/// without attempting to instantiate the component.
#[derive(Debug, Default)]
pub struct PullOnlyComponentEngine;

struct PulledComponent {
    bytes: usize,
}

impl CompiledComponent for PulledComponent {
    fn estimated_bytes(&self) -> usize {
        self.bytes
    }
}

#[async_trait]
impl ComponentEngine for PullOnlyComponentEngine {
    async fn compile(
        &self,
        descriptor: &ComponentDescriptor,
        artifact: &VerifiedArtifact,
    ) -> anyhow::Result<Arc<dyn CompiledComponent>> {
        let metadata = tokio::fs::metadata(artifact.path()).await?;
        anyhow::ensure!(
            metadata.is_file(),
            "verified component is not a regular file"
        );
        println!(
            "{}",
            serde_json::json!({
                "event": "virgil.extract.component_pulled.v1",
                "component_id": descriptor.component_id.as_str(),
                "component_version": descriptor.version.as_str(),
                "digest": artifact.digest().value,
                "size_bytes": artifact.size_bytes(),
                "cache_path": artifact.path(),
            })
        );
        Ok(Arc::new(PulledComponent {
            bytes: usize::try_from(metadata.len())?,
        }))
    }

    async fn execute(
        &self,
        _component: Arc<dyn CompiledComponent>,
        _envelope: &WorkEnvelope,
        _policy: &ExecutionPolicy,
    ) -> anyhow::Result<ComponentOutput> {
        Ok(ComponentOutput {
            objects: Vec::new(),
            emitted_records: 0,
        })
    }
}
