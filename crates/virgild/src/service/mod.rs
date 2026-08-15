pub mod aux;

use std::sync::Arc;

use chrono::Utc;
use uuid::Uuid;
use virgil_core::{
    jobs::Job,
    plans::{InputTransport, TramPlan},
    transport::WorkEnvelope,
};

use crate::{
    data::pgsql::postgres::PostgresRepository,
    proto::{
        domain::{ComponentRelease, DispatchJob, ScheduleRequest},
        error::ControlPlaneError,
    },
    service::aux::{validate_release, validate_subject_segment},
};

pub struct ControlPlane {
    repository: Arc<PostgresRepository>,
}

impl ControlPlane {
    pub fn new(repository: Arc<PostgresRepository>) -> Self {
        Self { repository }
    }

    pub async fn register_release(
        &self,
        release: &ComponentRelease,
    ) -> Result<(), ControlPlaneError> {
        validate_release(release)?;
        self.repository.register_release(release).await
    }

    pub async fn activate_release(
        &self,
        component_id: &str,
        version: &str,
    ) -> Result<(), ControlPlaneError> {
        self.repository
            .activate_release(component_id, version)
            .await
    }

    /// Derives all scheduling authority from the active component plan.
    pub async fn schedule(
        &self,
        request: ScheduleRequest,
    ) -> Result<DispatchJob, ControlPlaneError> {
        validate_subject_segment("subsystem", &request.subsystem_id)?;
        validate_subject_segment("component", &request.component_id)?;

        let component_plan = self
            .repository
            .resolve_active_component_plan(&request.subsystem_id, &request.component_id)
            .await?;

        let binding = component_plan
            .binding(&request.component_id)
            .map_err(|error| ControlPlaneError::Invalid(error.to_string()))?;

        let release = self
            .repository
            .resolve_release(
                binding.component_id.as_str(),
                binding.version.as_ref().map(|version| version.as_str()),
            )
            .await?;

        let dispatch_id = Uuid::now_v7();
        let job = build_authorized_job(&component_plan, &request, dispatch_id, &release)?;

        let dispatch = DispatchJob {
            dispatch_id,
            subject: match &component_plan.transport.input {
                InputTransport::Nats { subject, .. } => subject.clone(),
                InputTransport::Local => {
                    return Err(ControlPlaneError::Invalid(
                        "scheduled tram cannot use local input".into(),
                    ));
                }
            },
            envelope: WorkEnvelope {
                schema_version: 1,
                subsystem_id: component_plan.subsystem_id.clone(),
                tram_id: component_plan.tram_id.clone(),
                job,
            },
            created_at: Utc::now(),
        };

        self.repository.enqueue_job(&dispatch).await?;
        Ok(dispatch)
    }
}

/// The pure scheduling decision, isolated from Postgres I/O so it can be
/// exercised directly: given the trusted active component runtime plan and a resolved
/// release, this is the only place a `Job` gets built. `ScheduleRequest`
/// carries no capability or limit fields at all, so nothing here can read
/// authority from the caller — it comes entirely from `component_plan`.
fn build_authorized_job(
    component_plan: &TramPlan,
    request: &ScheduleRequest,
    dispatch_id: Uuid,
    release: &ComponentRelease,
) -> Result<Job, ControlPlaneError> {
    let binding = component_plan
        .binding(&request.component_id)
        .map_err(|error| ControlPlaneError::Invalid(error.to_string()))?;

    if release.component_id != release.descriptor.component_id.as_str()
        || release.version != release.descriptor.version.as_str()
    {
        return Err(ControlPlaneError::Invalid(
            "release identity does not match its component descriptor".to_owned(),
        ));
    }

    // Defense in depth: the worker is the authoritative enforcer of this
    // same check at invoke time, against its own pinned plan.
    binding
        .authorize_descriptor(&release.descriptor)
        .map_err(|error| ControlPlaneError::Invalid(error.to_string()))?;

    let job = Job {
        schema_version: 2,
        id: dispatch_id.to_string(),
        idempotency_key: request.idempotency_key.clone(),
        execution: request.execution.clone(),
        binding_id: binding.id.clone(),
        descriptor_ref: release.descriptor_ref.clone(),
        inputs: request.inputs.clone(),
        attempt: 0,
    };

    job.validate()
        .map_err(|error| ControlPlaneError::Invalid(error.to_string()))?;

    Ok(job)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use virgil_core::{
        audit::{AuditFailurePolicy, AuditPlan, AuditSinkPlan},
        components::{
            AbiVersion, ComponentDescriptor, ComponentId, ComponentVersion, ContractId,
            HostCapability,
        },
        context::ExecutionContext,
        jobs::InvocationLimits,
        objects::{ContentDigest, ObjectRef, SignedObjectRef},
        plans::{
            ComponentBinding, InputTransport, OutputTransport, ScopePolicy, SecurityPlan,
            TransportPlan, WorkerPlan,
        },
    };

    use super::*;

    fn descriptor_ref() -> anyhow::Result<SignedObjectRef> {
        Ok(SignedObjectRef {
            payload_kind: "component_descriptor".into(),
            schema_version: 1,
            object: ObjectRef::immutable(
                "local",
                "dev",
                "descriptors/csv-to-json-0.1.0.json",
                ContentDigest::blake3("a".repeat(64))?,
                16,
                "application/json",
            )?,
            signing_key_id: "development".into(),
            signature: vec![1],
        })
    }

    fn release(capabilities: BTreeSet<HostCapability>) -> anyhow::Result<ComponentRelease> {
        Ok(ComponentRelease {
            component_id: "virgil.csv-to-json".into(),
            version: "0.1.0".into(),
            descriptor_ref: descriptor_ref()?,
            descriptor: ComponentDescriptor {
                component_id: ComponentId::declared("virgil.csv-to-json")?,
                version: ComponentVersion::declared("0.1.0")?,
                abi: AbiVersion::declared("virgil:vact-demo@0.1.0")?,
                artifact: ObjectRef::immutable(
                    "local",
                    "dev",
                    "csv-to-json.wasm",
                    ContentDigest::blake3("b".repeat(64))?,
                    32,
                    "application/wasm+component",
                )?,
                accepts: BTreeSet::from([ContractId::declared("document.csv")?]),
                emits: BTreeSet::from([ContractId::declared("records.csv.json")?]),
                required_capabilities: capabilities,
                default_limits: None,
            },
        })
    }

    fn component_plan() -> anyhow::Result<TramPlan> {
        use virgil_core::components::ComponentType;

        Ok(TramPlan {
            schema_version: 2,
            subsystem_id: "csv-transform".into(),
            tram_id: "csv".into(),
            bindings: vec![ComponentBinding {
                id: "virgil.csv-to-json".into(),
                component_type: ComponentType::Worker,
                component_id: ComponentId::declared("virgil.csv-to-json")?,
                version: Some(ComponentVersion::declared("0.1.0")?),
                accepts: BTreeSet::from([ContractId::declared("document.csv")?]),
                emits: BTreeSet::from([ContractId::declared("records.csv.json")?]),
                capabilities: BTreeSet::new(),
                limits: InvocationLimits {
                    maximum_memory_bytes: 64 * 1024 * 1024,
                    maximum_fuel: 10_000_000,
                    timeout_ms: 5_000,
                    maximum_output_bytes: 1024 * 1024,
                },
            }],
            transport: TransportPlan {
                input: InputTransport::Local,
                output: OutputTransport::Stdout,
            },
            security: SecurityPlan {
                scope: ScopePolicy::PublicOnly,
            },
            audit: AuditPlan {
                sink: AuditSinkPlan::Snoop {
                    subject: "virgil.audit.csv-transform".into(),
                },
                failure_policy: AuditFailurePolicy::Required,
            },
            worker: WorkerPlan {
                artifact_cache_bytes: 256 * 1024 * 1024,
                compiled_cache_bytes: 256 * 1024 * 1024,
                maximum_concurrency: 1,
            },
        })
    }

    fn request() -> anyhow::Result<ScheduleRequest> {
        Ok(ScheduleRequest {
            execution: ExecutionContext::public("execution-1", "trace-1"),
            subsystem_id: "csv-transform".into(),
            component_id: "virgil.csv-to-json".into(),
            inputs: vec![],
            idempotency_key: "csv-test-1".into(),
        })
    }

    #[test]
    fn schedule_request_has_no_capability_or_limit_fields_at_all() {
        // Structural guarantee, not a runtime check: this simply would not
        // compile if `ScheduleRequest` grew a `capabilities` or `limits`
        // field again, since nothing here reads one.
        let _ = ScheduleRequest {
            execution: ExecutionContext::public("e", "t"),
            subsystem_id: "s".into(),
            component_id: "c".into(),
            inputs: vec![],
            idempotency_key: "i".into(),
        };
    }

    #[test]
    fn a_job_is_built_using_only_the_active_component_authority() -> anyhow::Result<()> {
        let plan = component_plan()?;
        let mut request = request()?;
        request.inputs = vec![virgil_core::jobs::TypedObjectRef {
            contract: ContractId::declared("document.csv")?,
            object: ObjectRef::immutable(
                "local",
                "dev",
                "companies.csv",
                ContentDigest::blake3("c".repeat(64))?,
                10,
                "text/csv",
            )?,
        }];
        let release = release(BTreeSet::new())?;

        let job = build_authorized_job(&plan, &request, Uuid::nil(), &release)?;
        assert_eq!(job.binding_id, "virgil.csv-to-json");
        assert_eq!(job.descriptor_ref, release.descriptor_ref);
        Ok(())
    }

    #[test]
    fn scheduling_against_an_unknown_binding_is_rejected() -> anyhow::Result<()> {
        let plan = component_plan()?;
        let mut request = request()?;
        request.component_id = "does-not-exist".into();
        let release = release(BTreeSet::new())?;

        let error = build_authorized_job(&plan, &request, Uuid::nil(), &release)
            .expect_err("unknown binding must be rejected");
        assert!(error.to_string().contains("unknown component binding id"));
        Ok(())
    }

    #[test]
    fn a_release_requiring_an_ungranted_capability_cannot_be_scheduled() -> anyhow::Result<()> {
        let plan = component_plan()?;
        let request = request()?;
        // The component plan grants no capabilities; nothing in the request
        // could have widened that even if it tried, because `ScheduleRequest`
        // has no capability field to widen it with.
        let release = release(BTreeSet::from([HostCapability::HttpApprovedSource]))?;

        let error = build_authorized_job(&plan, &request, Uuid::nil(), &release)
            .expect_err("ungranted capability must be rejected");
        assert!(error.to_string().contains("capability"));
        Ok(())
    }
}
