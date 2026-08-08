use anyhow::{Result, anyhow};
use serde::{Deserialize, Serialize};

use crate::{
    artifact::ArtifactReader,
    component::{ComponentRegistry, ExtractionContext},
    pipeline::{ExtractionEventSink, ExtractionReport},
};

/// Compiler-facing execution plan. Virlang owns authoring and validation; the
/// extract crate receives only resolved component IDs and revisions.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExtractionPlan {
    pub plan_id: String,
    pub decoder: ComponentRef,
    pub analyzers: Vec<ComponentRef>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ComponentRef {
    pub id: String,
    pub revision: u32,
}

pub fn execute_decoder(
    registry: &ComponentRegistry,
    plan: &ExtractionPlan,
    context: &ExtractionContext,
    artifact: &mut dyn ArtifactReader,
    sink: &mut dyn ExtractionEventSink,
) -> Result<ExtractionReport> {
    let decoder = registry
        .decoder(&plan.decoder.id)
        .ok_or_else(|| anyhow!("unknown decoder component: {}", plan.decoder.id))?;
    let descriptor = decoder.descriptor();

    if descriptor.revision != plan.decoder.revision {
        return Err(anyhow!(
            "component revision mismatch for {}: plan requested {}, registry has {}",
            descriptor.id,
            plan.decoder.revision,
            descriptor.revision
        ));
    }

    decoder.decode(context, artifact, sink)
}
