use std::collections::BTreeSet;

use valle_core::{
    components::ComponentType,
    jobs::NativeServiceTarget,
    workflow::{PageIndexPin, WorkflowPlan, WorkflowRoute},
};

use crate::{
    data::pgsql::postgres::PostgresRepository,
    proto::{
        deploy::DeploymentPlan, error::ControlPlaneError, transform::native_transform_binding,
    },
};

pub const DEFAULT_MAX_HOPS: u32 = 16;

/// Builds and validates the pinned `WorkflowPlan` for an active deployment.
///
/// Returns `Ok(None)` if the deployment has no outbound routes.
/// Otherwise, resolves real signed component references for component targets
/// or native service targets for service targets; never produces placeholders.
pub async fn build_workflow_plan(
    repository: &PostgresRepository,
    deployment: &DeploymentPlan,
) -> Result<Option<WorkflowPlan>, ControlPlaneError> {
    let has_routes = deployment
        .runners
        .iter()
        .any(|runner| !runner.plan.routes.is_empty());
    let mut page_index = Vec::new();
    for runner in &deployment.runners {
        for output in &runner.plan.page_index {
            page_index.push(PageIndexPin {
                binding_id: output.binding_id.clone(),
                tram_id: runner.plan.tram_id.clone(),
                contract: output.contract.clone(),
            });
        }
    }
    page_index.sort();
    if !has_routes {
        // Only routed deployments carry a workflow plan today. Refuse rather
        // than silently drop an opt-in the plan could not pin.
        if !page_index.is_empty() {
            return Err(ControlPlaneError::Invalid(
                "page indexing is pinned in the workflow plan, which only a deployment with \
                 routes has"
                    .into(),
            ));
        }
        return Ok(None);
    }

    let mut routes = Vec::new();
    let mut route_ids = BTreeSet::new();

    for runner in &deployment.runners {
        for route in &runner.plan.routes {
            if !route_ids.insert(route.route_id.clone()) {
                continue;
            }

            // Find target runner hosting target_binding_id
            let target_runner = deployment
                .runners
                .iter()
                .find(|r| r.plan.tram_id == route.target_tram_id)
                .ok_or_else(|| {
                    ControlPlaneError::Invalid(format!(
                        "target runner `{}` for route `{}` not found in deployment",
                        route.target_tram_id, route.route_id
                    ))
                })?;

            let target_binding = target_runner
                .plan
                .binding(&route.target_binding_id)
                .map_err(|e| ControlPlaneError::Invalid(e.to_string()))?;

            let (descriptor_ref, native_service) = match target_binding.component_type {
                ComponentType::Service => {
                    let service_cfg = target_runner.service.as_ref().ok_or_else(|| {
                        ControlPlaneError::Invalid(format!(
                            "target runner `{}` has no service configuration for binding `{}`",
                            target_runner.plan.tram_id, target_binding.id
                        ))
                    })?;
                    let native = service_cfg
                        .native_for(target_binding)
                        .map_err(|e| ControlPlaneError::Invalid(e.to_string()))?;
                    // A catalog transform target is admitted by Valled per job,
                    // so its route must say which definition; nothing else may.
                    let transform_target = native_transform_binding(
                        &deployment.world_id,
                        &target_runner.plan.tram_id,
                        native,
                        &target_binding.id,
                    )
                    .map_err(|e| ControlPlaneError::Invalid(e.to_string()))?;
                    if transform_target
                        .as_ref()
                        .is_some_and(|binding| binding.requires_provenance)
                    {
                        return Err(ControlPlaneError::Invalid(format!(
                            "route `{}` cannot supply the paired capture required by `{}`",
                            route.route_id, target_binding.id
                        )));
                    }
                    if transform_target.is_some() != route.transform_id.is_some() {
                        return Err(ControlPlaneError::Invalid(format!(
                            "route `{}` {} a transform id",
                            route.route_id,
                            if transform_target.is_some() {
                                "targets a catalog transform service and must name"
                            } else {
                                "does not target a catalog transform service and cannot name"
                            }
                        )));
                    }
                    let target = NativeServiceTarget {
                        service_id: native.descriptor.service_id.clone(),
                        version: native.descriptor.version.clone(),
                        image: native.descriptor.image.clone(),
                        transform: None,
                    };
                    (None, Some(target))
                }
                _ => {
                    let release = repository
                        .resolve_release(
                            target_binding.component_id.as_str(),
                            target_binding.version.as_ref().map(|v| v.as_str()),
                        )
                        .await?;
                    (Some(release.descriptor_ref.clone()), None)
                }
            };

            routes.push(WorkflowRoute {
                id: route.route_id.clone(),
                from_binding_id: route.source_binding_id.clone(),
                from_tram_id: runner.plan.tram_id.clone(),
                contract: route.contract.clone(),
                to_binding_id: route.target_binding_id.clone(),
                to_tram_id: route.target_tram_id.clone(),
                to_subject: route.target_subject.clone(),
                descriptor_ref,
                native_service,
                transform_id: route.transform_id.clone(),
            });
        }
    }

    let plan = WorkflowPlan {
        schema_version: 1,
        deployment_id: deployment.deployment_id.to_string(),
        world_id: deployment.world_id.clone(),
        max_hops: DEFAULT_MAX_HOPS,
        routes,
        page_index,
    };
    plan.validate()
        .map_err(|e| ControlPlaneError::Invalid(e.to_string()))?;
    Ok(Some(plan))
}

#[async_trait::async_trait]
pub trait WorkflowReadinessCheck: Send + Sync {
    async fn check_ready(&self, plan: &WorkflowPlan) -> Result<(), ControlPlaneError>;
}

#[derive(Clone)]
pub struct NatsWorkflowReadiness {
    jetstream: async_nats::jetstream::Context,
}

impl NatsWorkflowReadiness {
    pub fn new(jetstream: async_nats::jetstream::Context) -> Self {
        Self { jetstream }
    }
}

#[async_trait::async_trait]
impl WorkflowReadinessCheck for NatsWorkflowReadiness {
    async fn check_ready(&self, plan: &WorkflowPlan) -> Result<(), ControlPlaneError> {
        let mut stream = self
            .jetstream
            .get_stream(crate::deploy::runtime::topology::COMMANDS_STREAM)
            .await
            .map_err(|e| {
                ControlPlaneError::Conflict(format!("result stream not accessible: {e}"))
            })?;

        let info = stream.info().await.map_err(|e| {
            ControlPlaneError::Conflict(format!("cannot read result stream info: {e}"))
        })?;
        if info.config.retention == async_nats::jetstream::stream::RetentionPolicy::Interest {
            return Err(ControlPlaneError::Conflict(
                "result stream has Interest retention which allows silent message loss".into(),
            ));
        }
        if info.config.discard != async_nats::jetstream::stream::DiscardPolicy::New
            && !info.config.max_age.is_zero()
        {
            return Err(ControlPlaneError::Conflict(
                "result stream does not retain unconsumed results without silent loss".into(),
            ));
        }

        let mut workflow_runners = std::collections::BTreeSet::new();
        for route in &plan.routes {
            workflow_runners.insert(route.from_tram_id.as_str());
            workflow_runners.insert(route.to_tram_id.as_str());
        }

        for runner in workflow_runners {
            let consumer_name =
                valle_core::workflow::workflow_consumer_name(&plan.deployment_id, runner);
            if let Err(e) = stream.consumer_info(&consumer_name).await {
                return Err(ControlPlaneError::Conflict(format!(
                    "result consumer `{consumer_name}` for runner `{runner}` is not ready: {e}"
                )));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::proto::deploy::{ContainerSpec, DeployedRunner, DeploymentPlan};
    use uuid::Uuid;
    use valle_core::{
        audit::{AuditFailurePolicy, AuditPlan, AuditSinkPlan},
        plans::{
            InputTransport, OutputTransport, ReplicaPolicy, ScopePolicy, SecurityPlan,
            SystemRunnerPlan, TransportPlan, WorkerPlan,
        },
    };

    #[tokio::test]
    async fn unrouted_deployment_produces_no_workflow_plan() {
        let pool = sqlx::PgPool::connect_lazy("postgres://localhost/unused").unwrap();
        let repo = PostgresRepository::new(pool);
        let deployment = DeploymentPlan {
            schema_version: 5,
            deployment_id: Uuid::now_v7(),
            world_id: "world-1".into(),
            manifest_digest: "digest".into(),
            container: ContainerSpec::vworker("valle/vworker:latest"),
            runners: vec![DeployedRunner {
                object: valle_core::objects::ObjectRef::immutable(
                    "primary",
                    "valle-plans",
                    "r1.json",
                    valle_core::objects::ContentDigest::blake3("a".repeat(64)).unwrap(),
                    10,
                    "application/json",
                )
                .unwrap(),
                replicas: ReplicaPolicy::default(),
                plan: SystemRunnerPlan {
                    schema_version: 2,
                    system_id: "sys".into(),
                    tram_id: "r1".into(),
                    bindings: vec![],
                    systems: vec![],
                    routes: vec![],
                    page_index: vec![],
                    transport: TransportPlan {
                        input: InputTransport::Local,
                        output: OutputTransport::Stdout,
                    },
                    security: SecurityPlan {
                        scope: ScopePolicy::PublicOnly,
                    },
                    audit: AuditPlan {
                        sink: AuditSinkPlan::Snoop {
                            subject: "audit".into(),
                        },
                        failure_policy: AuditFailurePolicy::Required,
                    },
                    worker: WorkerPlan {
                        artifact_cache_bytes: 1024,
                        compiled_cache_bytes: 1024,
                        maximum_concurrency: 1,
                    },
                },
                service: None,
            }],
        };

        let result = build_workflow_plan(&repo, &deployment).await.unwrap();
        assert!(result.is_none());
    }

    struct MockReadiness(bool);

    #[async_trait::async_trait]
    impl WorkflowReadinessCheck for MockReadiness {
        async fn check_ready(&self, _plan: &WorkflowPlan) -> Result<(), ControlPlaneError> {
            if self.0 {
                Ok(())
            } else {
                Err(ControlPlaneError::Conflict("consumers not ready".into()))
            }
        }
    }

    #[tokio::test]
    async fn readiness_check_blocks_when_consumers_not_ready() {
        let checker = MockReadiness(false);
        let plan = WorkflowPlan {
            schema_version: 1,
            deployment_id: "dep-1".into(),
            world_id: "w1".into(),
            max_hops: 4,
            routes: vec![],
            page_index: vec![],
        };
        let err = checker.check_ready(&plan).await.expect_err("must block");
        assert!(err.to_string().contains("consumers not ready"));

        let checker_ready = MockReadiness(true);
        assert!(checker_ready.check_ready(&plan).await.is_ok());
    }
}
