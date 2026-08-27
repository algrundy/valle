use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use crate::{
    components::ContractId,
    context::ExecutionContext,
    ecs::{SystemId, TramSnapshot, WorldId},
    objects::{ObjectRef, SignedObjectRef, validate_token},
};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TypedObjectRef {
    pub contract: ContractId,
    pub object: ObjectRef,
}

/// A distributed ECS system invocation against a world snapshot. The query is
/// resolved by the world owner; workers receive only the resulting tram batch
/// and return a validated command buffer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SystemRunJob {
    pub schema_version: u32,
    pub id: String,
    pub idempotency_key: String,
    pub execution: ExecutionContext,
    pub world_id: WorldId,
    pub system_id: SystemId,
    pub runner_id: String,
    pub input_revision: u64,
    pub changed_after: u64,
    pub trams: Vec<TramSnapshot>,
    pub attempt: u32,
}

impl SystemRunJob {
    pub fn validate(&self) -> anyhow::Result<()> {
        anyhow::ensure!(
            self.schema_version > 0,
            "system run schema version must be positive"
        );
        validate_token("system run id", &self.id)?;
        validate_token("system run idempotency key", &self.idempotency_key)?;
        validate_token("system runner id", &self.runner_id)?;
        validate_token("execution id", &self.execution.execution_id)?;
        validate_token("trace id", &self.execution.trace_id)?;
        anyhow::ensure!(
            self.changed_after <= self.input_revision,
            "change cursor is ahead of input revision"
        );
        anyhow::ensure!(
            !self.trams.is_empty(),
            "system run contains no matching trams"
        );
        let mut seen = BTreeSet::new();
        for tram in &self.trams {
            anyhow::ensure!(tram.generation > 0, "tram generation must be positive");
            anyhow::ensure!(
                seen.insert(&tram.tram_id),
                "system run contains a duplicate tram"
            );
        }
        Ok(())
    }
}

/// One component invocation against one unit of work. A job is not a
/// pipeline and does not contain a list of stages: it names exactly one
/// `ComponentBinding` (by id) within the worker's pinned `TramPlan`, and the
/// exact signed `ComponentDescriptor` reference to invoke against it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Job {
    pub schema_version: u32,
    pub id: String,
    pub idempotency_key: String,
    pub execution: ExecutionContext,

    pub binding_id: String,
    pub descriptor_ref: SignedObjectRef,

    pub inputs: Vec<TypedObjectRef>,
    pub attempt: u32,
}

impl Job {
    pub fn validate(&self) -> anyhow::Result<()> {
        anyhow::ensure!(
            self.schema_version > 0,
            "job schema version must be positive"
        );

        validate_token("job id", &self.id)?;
        validate_token("idempotency key", &self.idempotency_key)?;
        validate_token("component binding id", &self.binding_id)?;
        validate_token("execution id", &self.execution.execution_id)?;
        validate_token("trace id", &self.execution.trace_id)?;

        self.descriptor_ref.validate()?;

        anyhow::ensure!(!self.inputs.is_empty(), "job has no inputs");

        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InvocationLimits {
    /// Maximum linear memory available to the WASM invocation.
    pub maximum_memory_bytes: u64,

    /// Maximum Wasmtime fuel consumed by the invocation.
    pub maximum_fuel: u64,

    /// Wall-clock deadline for one invocation.
    pub timeout_ms: u64,

    /// Maximum total bytes the invocation may emit.
    pub maximum_output_bytes: u64,
}

impl InvocationLimits {
    pub fn validate(&self) -> anyhow::Result<()> {
        anyhow::ensure!(
            self.maximum_memory_bytes > 0,
            "invocation memory limit must be positive"
        );
        anyhow::ensure!(
            self.maximum_fuel > 0,
            "invocation fuel limit must be positive"
        );
        anyhow::ensure!(self.timeout_ms > 0, "invocation timeout must be positive");
        anyhow::ensure!(
            self.maximum_output_bytes > 0,
            "invocation output limit must be positive"
        );
        Ok(())
    }

    /// The tram binding's limits are authoritative. A component descriptor's
    /// defaults, if present, may only tighten them further — never raise
    /// them. `self` is treated as the binding (authoritative) limit.
    pub fn effective(&self, descriptor_default: Option<&InvocationLimits>) -> InvocationLimits {
        match descriptor_default {
            None => self.clone(),
            Some(default) => InvocationLimits {
                maximum_memory_bytes: self.maximum_memory_bytes.min(default.maximum_memory_bytes),
                maximum_fuel: self.maximum_fuel.min(default.maximum_fuel),
                timeout_ms: self.timeout_ms.min(default.timeout_ms),
                maximum_output_bytes: self.maximum_output_bytes.min(default.maximum_output_bytes),
            },
        }
    }
}
