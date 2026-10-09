pub mod aux;
pub mod workflow;

use std::sync::Arc;

use uuid::Uuid;
use valle_core::{
    components::ComponentType, releases::ComponentRelease, workflow::WorkflowState,
};

use crate::{
    data::pgsql::{
        pgpieces::jobs::{ScheduledJobSelection, TransformJobSelection},
        postgres::PostgresRepository,
    },
    proto::{
        domain::{DispatchJob, ScheduleRequest},
        error::ControlPlaneError,
        transform::native_transform_binding,
    },
    service::{
        aux::{
            build_authorized_job, build_service_job, dispatch, idempotency_scope,
            scheduled_request_digest, transform_request_digest, validate_subject_segment,
        },
        workflow::WorkflowReadinessCheck,
    },
};

pub struct ControlPlane {
    repository: Arc<PostgresRepository>,
    readiness: Option<Arc<dyn WorkflowReadinessCheck>>,
}

impl ControlPlane {
    pub fn new(repository: Arc<PostgresRepository>) -> Self {
        Self {
            repository,
            readiness: None,
        }
    }

    pub fn with_readiness(mut self, readiness: Arc<dyn WorkflowReadinessCheck>) -> Self {
        self.readiness = Some(readiness);
        self
    }

    /// Read access to the same repository, for admin surfaces that need to
    /// confirm a write took effect. Deliberately read-shaped: callers get the
    /// repository, not a second path into scheduling authority.
    pub fn repository(&self) -> &PostgresRepository {
        &self.repository
    }

    pub async fn register_release(
        &self,
        release: &ComponentRelease,
    ) -> Result<(), ControlPlaneError> {
        release
            .validate()
            .map_err(|error| ControlPlaneError::Invalid(error.to_string()))?;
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
        validate_subject_segment("world", &request.world_id)?;
        validate_subject_segment("system", &request.system_id)?;

        let component_plan = self
            .repository
            .resolve_active_system_plan(&request.world_id, &request.system_id)
            .await?;

        let binding = component_plan
            .binding(&request.system_id)
            .map_err(|error| ControlPlaneError::Invalid(error.to_string()))?;

        if binding.component_type == ComponentType::Service {
            return self.schedule_service(request).await;
        }
        if request.transform_id.is_some() {
            return Err(ControlPlaneError::Invalid(format!(
                "system `{}` is not a transform service and cannot select a transform",
                request.system_id
            )));
        }

        let release = self
            .repository
            .resolve_release(
                binding.component_id.as_str(),
                binding.version.as_ref().map(|version| version.as_str()),
            )
            .await?;

        let active_dep = self
            .repository
            .resolve_active_deployment_plan(&request.world_id)
            .await?;
        let workflow_plan = match &active_dep {
            Some(dep) => workflow::build_workflow_plan(&self.repository, dep).await?,
            None => None,
        };
        if let Some(plan) = &workflow_plan {
            match &self.readiness {
                Some(readiness) => readiness.check_ready(plan).await?,
                None => {
                    return Err(ControlPlaneError::Conflict(format!(
                        "world `{}` has routed workflows but no readiness checker is installed; cannot schedule before result consumers are verified ready",
                        request.world_id
                    )));
                }
            }
        }
        let workflow_state = workflow_plan.map(|plan| WorkflowState {
            plan,
            trail: Vec::new(),
        });

        let dispatch_id = Uuid::now_v7();
        let selection = ScheduledJobSelection {
            world_id: &request.world_id,
            binding_id: &request.system_id,
            scope_key: idempotency_scope(&request.execution.scope),
            idempotency_key: &request.idempotency_key,
            request_digest: scheduled_request_digest(&request)?,
        };
        self.repository
            .enqueue_idempotent_job(selection, || {
                let job = build_authorized_job(
                    &component_plan,
                    &request,
                    dispatch_id,
                    &release,
                    workflow_state,
                )?;
                dispatch(&component_plan, dispatch_id, job)
            })
            .await
    }

    /// The service lane: authority is the native service the promoted
    /// deployment pinned for this binding. A transform service additionally
    /// resolves the requested transform inside the binding's namespace and
    /// pins its active revision's exact digest, atomically with the job.
    async fn schedule_service(
        &self,
        request: ScheduleRequest,
    ) -> Result<DispatchJob, ControlPlaneError> {
        let service = self
            .repository
            .resolve_active_native_service(&request.world_id, &request.system_id)
            .await?;
        let transform_binding = native_transform_binding(
            &request.world_id,
            &service.runner_id,
            &service.native,
            &request.system_id,
        )
        .map_err(|error| ControlPlaneError::Invalid(error.to_string()))?;

        let active_dep = self
            .repository
            .resolve_active_deployment_plan(&request.world_id)
            .await?;
        let workflow_plan = match &active_dep {
            Some(dep) => workflow::build_workflow_plan(&self.repository, dep).await?,
            None => None,
        };
        if let Some(plan) = &workflow_plan {
            match &self.readiness {
                Some(readiness) => readiness.check_ready(plan).await?,
                None => {
                    return Err(ControlPlaneError::Conflict(format!(
                        "world `{}` has routed workflows but no readiness checker is installed; cannot schedule before result consumers are verified ready",
                        request.world_id
                    )));
                }
            }
        }
        let workflow_state = workflow_plan.map(|plan| WorkflowState {
            plan,
            trail: Vec::new(),
        });

        let dispatch_id = Uuid::now_v7();
        match (transform_binding, request.transform_id.as_deref()) {
            (None, None) => {
                let selection = ScheduledJobSelection {
                    world_id: &request.world_id,
                    binding_id: &request.system_id,
                    scope_key: idempotency_scope(&request.execution.scope),
                    idempotency_key: &request.idempotency_key,
                    request_digest: scheduled_request_digest(&request)?,
                };
                self.repository
                    .enqueue_idempotent_job(selection, || {
                        let job = build_service_job(
                            &service.plan,
                            &request,
                            dispatch_id,
                            &service.native,
                            None,
                            workflow_state,
                        )?;
                        dispatch(&service.plan, dispatch_id, job)
                    })
                    .await
            }
            (None, Some(_)) => Err(ControlPlaneError::Invalid(format!(
                "service `{}` does not run catalog transforms",
                request.system_id
            ))),
            (Some(_), None) => Err(ControlPlaneError::Invalid(format!(
                "transform service `{}` requires a transform id",
                request.system_id
            ))),
            (Some(authority), Some(transform_id)) => {
                valle_core::services::validate_transform_id(transform_id)
                    .map_err(|error| ControlPlaneError::Invalid(error.to_string()))?;
                let selection = TransformJobSelection {
                    binding: &authority,
                    transform_id,
                    scope_key: idempotency_scope(&request.execution.scope),
                    idempotency_key: &request.idempotency_key,
                    request_digest: transform_request_digest(&request, transform_id)?,
                };
                self.repository
                    .enqueue_transform_job(selection, |record| {
                        let job = build_service_job(
                            &service.plan,
                            &request,
                            dispatch_id,
                            &service.native,
                            Some((&authority, record.reference.clone())),
                            workflow_state,
                        )?;
                        dispatch(&service.plan, dispatch_id, job)
                    })
                    .await
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use valle_core::{
        audit::{AuditFailurePolicy, AuditPlan, AuditSinkPlan},
        components::{
            AbiVersion, ComponentDescriptor, ComponentId, ComponentVersion, ContractId,
            HostCapability, WIT_CONTRACT_MEDIA_TYPE,
        },
        context::ExecutionContext,
        jobs::InvocationLimits,
        objects::{ContentDigest, ObjectRef, SignedObjectRef},
        plans::{
            ComponentBinding, InputTransport, OutputTransport, ScopePolicy, SecurityPlan, TramPlan,
            TransportPlan, WorkerPlan,
        },
        releases::{COMPONENT_DESCRIPTOR_PAYLOAD_KIND, COMPONENT_DESCRIPTOR_SCHEMA_VERSION},
    };

    use super::*;

    fn descriptor_ref() -> anyhow::Result<SignedObjectRef> {
        Ok(SignedObjectRef {
            payload_kind: COMPONENT_DESCRIPTOR_PAYLOAD_KIND.to_owned(),
            schema_version: COMPONENT_DESCRIPTOR_SCHEMA_VERSION,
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
        let wit_contract = ObjectRef::immutable(
            "primary",
            "valle-components",
            "contracts/blake3/ab/abcdef1234567890.wit",
            ContentDigest::blake3("a".repeat(64))?,
            2048,
            WIT_CONTRACT_MEDIA_TYPE,
        )?;
        Ok(ComponentRelease {
            component_id: "valle.csv-to-json".into(),
            version: "0.1.0".into(),
            descriptor_ref: descriptor_ref()?,
            descriptor: ComponentDescriptor {
                component_id: ComponentId::declared("valle.csv-to-json")?,
                version: ComponentVersion::declared("0.1.0")?,
                abi: AbiVersion::declared("valle:vact-demo@0.1.0")?,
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
                wit_contract,
                catalog: valle_core::components::ComponentCatalog::minimal(
                    "catalog/csv-to-json",
                    "CSV to JSON",
                    "Converts CSV documents into JSON records.",
                    valle_core::components::ComponentCatalogKind::Extractor,
                    valle_core::components::ComponentExecutionMode::Job,
                    "extractor",
                    "documents",
                    &BTreeSet::from([ContractId::declared("document.csv")?]),
                    &BTreeSet::from([ContractId::declared("records.csv.json")?]),
                ),
            },
        })
    }

    fn component_plan() -> anyhow::Result<TramPlan> {
        use valle_core::components::ComponentType;

        Ok(TramPlan {
            schema_version: 2,
            system_id: "csv-transform".into(),
            tram_id: "csv".into(),
            bindings: vec![ComponentBinding {
                id: "valle.csv-to-json".into(),
                component_type: ComponentType::Worker,
                component_id: ComponentId::declared("valle.csv-to-json")?,
                version: Some(ComponentVersion::declared("0.1.0")?),
                configuration: std::collections::BTreeMap::new(),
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
            systems: vec![],
            routes: vec![],
            transport: TransportPlan {
                input: InputTransport::Local,
                output: OutputTransport::Stdout,
            },
            security: SecurityPlan {
                scope: ScopePolicy::PublicOnly,
            },
            audit: AuditPlan {
                sink: AuditSinkPlan::Snoop {
                    subject: "valle.audit.csv-transform".into(),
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
            world_id: "csv-transform".into(),
            system_id: "valle.csv-to-json".into(),
            inputs: vec![],
            idempotency_key: "csv-test-1".into(),
            transform_id: None,
        })
    }

    #[test]
    fn schedule_request_has_no_capability_or_limit_fields_at_all() {
        // Structural guarantee, not a runtime check: this simply would not
        // compile if `ScheduleRequest` grew a `capabilities` or `limits`
        // field again, since nothing here reads one.
        let _ = ScheduleRequest {
            execution: ExecutionContext::public("e", "t"),
            world_id: "w".into(),
            system_id: "s".into(),
            inputs: vec![],
            idempotency_key: "i".into(),
            transform_id: None,
        };
    }

    #[test]
    fn a_job_is_built_using_only_the_active_component_authority() -> anyhow::Result<()> {
        let plan = component_plan()?;
        let mut request = request()?;
        request.inputs = vec![valle_core::jobs::TypedObjectRef {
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

        let job = build_authorized_job(&plan, &request, Uuid::nil(), &release, None)?;
        assert_eq!(job.binding_id, "valle.csv-to-json");
        assert_eq!(job.descriptor_ref, Some(release.descriptor_ref));
        assert!(job.native_service.is_none());
        assert!(job.workflow.is_none());
        Ok(())
    }

    #[test]
    fn a_job_with_workflow_carries_pinned_plan_and_empty_trail() -> anyhow::Result<()> {
        let plan = component_plan()?;
        let mut request = request()?;
        request.inputs = vec![valle_core::jobs::TypedObjectRef {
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

        let workflow_plan = valle_core::workflow::WorkflowPlan {
            schema_version: 1,
            deployment_id: "dep-1".into(),
            world_id: "csv-transform".into(),
            max_hops: 4,
            routes: vec![valle_core::workflow::WorkflowRoute {
                id: "r1".into(),
                from_binding_id: "valle.csv-to-json".into(),
                from_tram_id: "csv".into(),
                contract: ContractId::declared("records.csv.json")?,
                to_binding_id: "valle.sink".into(),
                to_tram_id: "sink".into(),
                to_subject: "valle.deployments.dep1.runners.sink.runs".into(),
                descriptor_ref: Some(release.descriptor_ref.clone()),
                native_service: None,
            }],
        };
        let workflow_state = Some(WorkflowState {
            plan: workflow_plan.clone(),
            trail: Vec::new(),
        });

        let job = build_authorized_job(&plan, &request, Uuid::nil(), &release, workflow_state)?;
        assert_eq!(job.binding_id, "valle.csv-to-json");
        assert_eq!(
            job.workflow,
            Some(WorkflowState {
                plan: workflow_plan,
                trail: Vec::new(),
            })
        );
        Ok(())
    }

    #[test]
    fn scheduling_against_an_unknown_binding_is_rejected() -> anyhow::Result<()> {
        let plan = component_plan()?;
        let mut request = request()?;
        request.system_id = "does-not-exist".into();
        let release = release(BTreeSet::new())?;

        let error = build_authorized_job(&plan, &request, Uuid::nil(), &release, None)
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

        let error = build_authorized_job(&plan, &request, Uuid::nil(), &release, None)
            .expect_err("ungranted capability must be rejected");
        assert!(error.to_string().contains("capability"));
        Ok(())
    }
}
