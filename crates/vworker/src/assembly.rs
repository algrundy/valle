use std::sync::Arc;

use async_trait::async_trait;
use virgil_core::plans::{InputTransport, SubscriptionPlan, OutputTransport};

use crate::{PlanBlobStore, PlanSource, Worker, WorkerBootstrap};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AdapterRequirements {
    pub input: InputAdapter,
    pub output: OutputAdapter,
    pub artifact_store: ArtifactAdapter,
    pub component_runtime: RuntimeAdapter,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputAdapter {
    Local,
    Nats,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutputAdapter {
    Stdout,
    Nats,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArtifactAdapter {
    FromObjectReferences,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RuntimeAdapter {
    Vact,
}



impl AdapterRequirements {
    pub fn from_plan(plan: &SubscriptionPlan) -> Self {
        Self {
            input: match &plan.transport.input {
                InputTransport::Local => InputAdapter::Local,
                InputTransport::Nats { .. } => InputAdapter::Nats,
            },
            output: match &plan.transport.output {
                OutputTransport::Stdout => OutputAdapter::Stdout,
                OutputTransport::Nats { .. } => OutputAdapter::Nats,
            },
            artifact_store: ArtifactAdapter::FromObjectReferences,
            component_runtime: RuntimeAdapter::Vact,
        }
    }
}

#[async_trait]
pub trait WorkerAssembler: Send + Sync {
    async fn assemble(
        &self,
        bootstrap: &WorkerBootstrap,
        plan: &PlanSource,
        requirements: AdapterRequirements,
    ) -> anyhow::Result<Worker>;
}

pub async fn run(
    bootstrap: &WorkerBootstrap,
    blobs: &dyn PlanBlobStore,
    assembler: &dyn WorkerAssembler,
) -> anyhow::Result<()> {
    let plan = bootstrap.load_plan(blobs).await?;
    let requirements = AdapterRequirements::from_plan(&plan.plan);
    let worker = assembler.assemble(bootstrap, &plan, requirements).await?;
    worker.run().await
}


