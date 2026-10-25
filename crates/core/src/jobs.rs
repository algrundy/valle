use serde::{Deserialize, Serialize};

use crate::{
    components::{ComponentId, ComponentVersion, ContractId},
    context::ExecutionContext,
    objects::{ObjectRef, SignedObjectRef, validate_token},
    services::{OciImageReference, TransformRef},
    workflow::WorkflowState,
};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TypedObjectRef {
    pub contract: ContractId,
    pub object: ObjectRef,
}

/// One invocation against one unit of work. A job is not a pipeline and does
/// not contain a list of stages: it names exactly one `ComponentBinding` (by
/// id) within the worker's pinned `TramPlan`, and exactly one target to
/// invoke against it — a signed WASM `ComponentDescriptor` reference on the
/// component lane, or the resident native service on the service lane.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Job {
    pub schema_version: u32,
    pub id: String,
    pub idempotency_key: String,
    pub execution: ExecutionContext,

    pub binding_id: String,
    /// Component lane only. Service jobs have no WASM descriptor and never
    /// carry a placeholder one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub descriptor_ref: Option<SignedObjectRef>,
    /// Service lane only: the native service Valled resolved from the
    /// promoted deployment when it scheduled this job.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub native_service: Option<NativeServiceTarget>,

    pub inputs: Vec<TypedObjectRef>,
    pub attempt: u32,
    /// Deployment-pinned route map and the branch's completed trail.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workflow: Option<WorkflowState>,
}

/// What a job invokes. Exactly one exists for a valid job.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JobTarget<'a> {
    Component(&'a SignedObjectRef),
    NativeService(&'a NativeServiceTarget),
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

        match self.target()? {
            JobTarget::Component(descriptor) => descriptor.validate()?,
            JobTarget::NativeService(service) => service.validate()?,
        }

        anyhow::ensure!(!self.inputs.is_empty(), "job has no inputs");

        if let Some(workflow) = &self.workflow {
            workflow.validate()?;
            anyhow::ensure!(
                workflow.trail.len() < workflow.plan.max_hops as usize,
                "workflow hop limit reached"
            );
        }

        Ok(())
    }

    pub fn target(&self) -> anyhow::Result<JobTarget<'_>> {
        match (&self.descriptor_ref, &self.native_service) {
            (Some(descriptor), None) => Ok(JobTarget::Component(descriptor)),
            (None, Some(service)) => Ok(JobTarget::NativeService(service)),
            (Some(_), Some(_)) => {
                anyhow::bail!("job names both a component descriptor and a native service")
            }
            (None, None) => anyhow::bail!("job names neither a component nor a native service"),
        }
    }

    /// The signed descriptor of a component-lane job.
    pub fn component_descriptor(&self) -> anyhow::Result<&SignedObjectRef> {
        match self.target()? {
            JobTarget::Component(descriptor) => Ok(descriptor),
            JobTarget::NativeService(_) => {
                anyhow::bail!("native service job has no component descriptor")
            }
        }
    }

    /// The native-service target of a service-lane job.
    pub fn native_service_target(&self) -> anyhow::Result<&NativeServiceTarget> {
        match self.target()? {
            JobTarget::NativeService(service) => Ok(service),
            JobTarget::Component(_) => {
                anyhow::bail!("component job has no native service target")
            }
        }
    }
}

/// The resident native service a service-lane job runs against.
///
/// This names, rather than grants: the worker still resolves the binding in
/// its pinned plan and refuses a target that is not the service the binding
/// authorizes. The image digest records exactly which build Valled deployed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NativeServiceTarget {
    pub service_id: ComponentId,
    pub version: ComponentVersion,
    pub image: OciImageReference,
    /// The exact catalog transform this job runs, for transform services.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transform: Option<TransformRef>,
}

impl NativeServiceTarget {
    pub fn validate(&self) -> anyhow::Result<()> {
        self.image.validate()?;
        if let Some(transform) = &self.transform {
            transform.validate()?;
        }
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::objects::ContentDigest;

    fn component_job_json() -> serde_json::Value {
        serde_json::json!({
            "schema_version": 2,
            "id": "job-1",
            "idempotency_key": "key-1",
            "execution": {
                "execution_id": "execution-1",
                "trace_id": "trace-1",
                "scope": {"visibility": "public"},
                "deadline_unix_ms": null
            },
            "binding_id": "csv-to-json",
            "descriptor_ref": {
                "payload_kind": "component_descriptor",
                "schema_version": 1,
                "object": {
                    "store_id": "local",
                    "bucket": "dev",
                    "object_key": "descriptors/csv-to-json.json",
                    "digest": {"algorithm": "blake3", "hex": "b".repeat(64)},
                    "size_bytes": 16,
                    "media_type": "application/json"
                },
                "signing_key_id": "development",
                "signature": [1]
            },
            "inputs": [{
                "contract": "document.csv",
                "object": {
                    "store_id": "local",
                    "bucket": "dev",
                    "object_key": "companies.csv",
                    "digest": {"algorithm": "blake3", "hex": "c".repeat(64)},
                    "size_bytes": 10,
                    "media_type": "text/csv"
                }
            }],
            "attempt": 0
        })
    }

    fn service_target() -> NativeServiceTarget {
        NativeServiceTarget {
            service_id: ComponentId::declared("valle:vtransform").unwrap(),
            version: ComponentVersion::declared("0.1.0").unwrap(),
            image: OciImageReference::pinned(
                "registry.local/valle/vtransform",
                ContentDigest::sha256("a".repeat(64)).unwrap(),
            )
            .unwrap(),
            transform: Some(TransformRef {
                id: "example-table".into(),
                revision: 1,
                digest: ContentDigest::blake3("d".repeat(64)).unwrap(),
            }),
        }
    }

    #[test]
    fn an_existing_component_job_deserializes_and_serializes_unchanged() {
        let wire = component_job_json();
        let job: Job = serde_json::from_value(wire.clone()).unwrap();
        job.validate().unwrap();
        assert!(matches!(job.target().unwrap(), JobTarget::Component(_)));
        assert!(job.native_service.is_none());
        // No new keys appear on the component wire shape.
        assert_eq!(serde_json::to_value(&job).unwrap(), wire);
    }

    #[test]
    fn a_service_job_carries_a_native_target_and_no_descriptor() {
        let mut job: Job = serde_json::from_value(component_job_json()).unwrap();
        job.descriptor_ref = None;
        job.native_service = Some(service_target());
        job.validate().unwrap();
        let wire = serde_json::to_value(&job).unwrap();
        assert!(wire.get("descriptor_ref").is_none());
        assert_eq!(wire["native_service"]["transform"]["revision"], 1);
        let decoded: Job = serde_json::from_value(wire).unwrap();
        assert_eq!(decoded, job);
        assert!(decoded.component_descriptor().is_err());
    }

    #[test]
    fn a_job_must_name_exactly_one_target() {
        let mut both: Job = serde_json::from_value(component_job_json()).unwrap();
        both.native_service = Some(service_target());
        assert!(both.validate().is_err());

        let mut neither: Job = serde_json::from_value(component_job_json()).unwrap();
        neither.descriptor_ref = None;
        assert!(neither.validate().is_err());
    }

    #[test]
    fn a_transform_reference_must_be_a_blake3_pin() {
        let mut target = service_target();
        target.transform.as_mut().unwrap().digest = ContentDigest::sha256("d".repeat(64)).unwrap();
        assert!(target.validate().is_err());
        let mut target = service_target();
        target.transform.as_mut().unwrap().revision = 0;
        assert!(target.validate().is_err());
    }
}
