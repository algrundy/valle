use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use crate::{
    components::{ComponentDescriptor, ContractId, HostCapability},
    context::ExecutionContext,
    objects::{ObjectRef, SignedObjectRef, validate_token},
    plans::StageLimits,
};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TypedObjectRef {
    pub contract: ContractId,
    pub object: ObjectRef,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResolvedJob {
    pub schema_version: u32,
    pub id: String,
    pub idempotency_key: String,
    pub execution: ExecutionContext,
    pub pipeline: ResolvedPipeline,
    pub inputs: Vec<TypedObjectRef>,
    pub attempt: u32,
}

impl ResolvedJob {
    pub fn validate(&self) -> anyhow::Result<()> {
        anyhow::ensure!(
            self.schema_version > 0,
            "job schema version must be positive"
        );
        validate_token("job id", &self.id)?;
        validate_token("idempotency key", &self.idempotency_key)?;
        anyhow::ensure!(
            !self.pipeline.stages.is_empty(),
            "resolved pipeline has no stages"
        );
        anyhow::ensure!(!self.inputs.is_empty(), "resolved job has no inputs");
        for stage in &self.pipeline.stages {
            stage.validate()?;
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResolvedPipeline {
    pub stages: Vec<ResolvedStage>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResolvedStage {
    pub id: String,
    pub descriptor_ref: SignedObjectRef,
    pub descriptor: ComponentDescriptor,
    pub capabilities: BTreeSet<HostCapability>,
    pub limits: StageLimits,
}

impl ResolvedStage {
    pub fn validate(&self) -> anyhow::Result<()> {
        validate_token("stage id", &self.id)?;
        self.descriptor_ref.validate()?;
        self.descriptor.validate()?;
        anyhow::ensure!(
            self.descriptor
                .required_capabilities
                .is_subset(&self.capabilities),
            "component requests a capability not granted by the resolved stage"
        );
        self.limits.validate()
    }
}
