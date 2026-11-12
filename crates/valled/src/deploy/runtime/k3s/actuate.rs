use std::{
    collections::{BTreeMap, BTreeSet, HashSet},
    sync::Arc,
};

use async_trait::async_trait;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::{
    deploy::{
        kubernetes::{LABEL_DEPLOYMENT_ID, LABEL_MANAGED_BY, LABEL_RUNNER_ID, MANAGED_BY, render},
        names::runner_workload_name,
        runtime::{
            DrainStatus, RunnerHealth, RunnerObservation, RunnerObservationStatus, RunnerOutcome,
            RunnerTarget, RuntimeActuator, RuntimeCleanup, topology::RuntimeTopology,
        },
    },
    proto::deploy::{DeployedRunner, DeploymentPlan},
};

use super::{
    client::{Kubectl, KubectlProcessRunner, KubernetesCommandRunner},
    config::K3sRuntimeConfig,
    observe::{
        PodInventory, WorkloadIdentity, observe_deployment, owned_deployment_id, pod_inventory,
    },
};

/// The resource kinds Valled owns in a namespace. ReplicaSets and pods are
/// deliberately absent: they belong to a Deployment, which removes them when
/// it goes.
const MANAGED_KINDS: &str = "deployment,configmap";

/// Actuates published plans onto k3s.
///
/// Valled declares one Deployment per runner and then converges and observes
/// it. Which pod shape that Deployment carries — Vworker alone for the system
/// lane, Vworker beside its native service for the service lane — is the
/// renderer's decision, and this actuator never re-derives it.
pub struct K3sActuator {
    config: K3sRuntimeConfig,
    kubectl: Arc<dyn KubernetesCommandRunner>,
    topology: RuntimeTopology,
}

impl K3sActuator {
    /// Builds the actuator, failing rather than degrading when either half of
    /// the runtime is unreachable: a control plane that cannot create
    /// consumers or talk to the cluster must not report plans as actuated.
    pub async fn connect(config: K3sRuntimeConfig) -> anyhow::Result<Self> {
        let kubectl: Arc<dyn KubernetesCommandRunner> =
            Arc::new(KubectlProcessRunner::new(&config.kubectl_binary));
        let reachable = kubectl
            .run(&["version".to_owned(), "--output=json".to_owned()], None)
            .await?;
        anyhow::ensure!(
            reachable.success,
            "`{} version` could not reach a Kubernetes cluster: {}",
            config.kubectl_binary,
            reachable.stderr
        );
        let topology =
            RuntimeTopology::connect(&config.control_nats_url, config.stream_max_age).await?;
        Ok(Self {
            config,
            kubectl,
            topology,
        })
    }

    /// Composes the actuator from parts. The command runner is the process
    /// boundary; injecting it is what lets the cluster-facing behavior be
    /// driven without a cluster.
    pub fn new(
        config: K3sRuntimeConfig,
        kubectl: Arc<dyn KubernetesCommandRunner>,
        topology: RuntimeTopology,
    ) -> Self {
        Self {
            config,
            kubectl,
            topology,
        }
    }

    fn workloads(&self) -> Workloads<'_> {
        Workloads {
            config: &self.config,
            kubectl: self.kubectl.as_ref(),
        }
    }
}

#[async_trait]
impl RuntimeActuator for K3sActuator {
    fn kind(&self) -> &'static str {
        "k3s"
    }

    async fn ensure_topology(&self, deployment: &DeploymentPlan) -> anyhow::Result<()> {
        for runner in &deployment.runners {
            self.topology.ensure_runner_topology(&runner.plan).await?;
        }
        if deployment.runners.iter().any(|r| !r.plan.routes.is_empty()) {
            self.topology.check_result_stream_retention().await?;
        }
        Ok(())
    }

    async fn apply(&self, deployment: &DeploymentPlan) -> anyhow::Result<Vec<RunnerOutcome>> {
        self.workloads().apply(deployment).await
    }

    async fn start_router(
        &self,
        deployment: &DeploymentPlan,
        plan: &valle_core::workflow::WorkflowPlan,
    ) -> anyhow::Result<()> {
        self.workloads().start_router(deployment, plan).await
    }

    async fn converge(
        &self,
        deployment: &DeploymentPlan,
        targets: &[RunnerTarget],
    ) -> anyhow::Result<Vec<RunnerObservation>> {
        self.workloads().converge(deployment, targets).await
    }

    async fn cleanup(&self, deployment: &DeploymentPlan) -> anyhow::Result<RuntimeCleanup> {
        let instances_removed = self
            .workloads()
            .remove_deployment_resources(deployment.deployment_id)
            .await?;
        let consumers_removed = self.topology.remove_deployment_topology(deployment).await?;
        Ok(RuntimeCleanup {
            instances_removed,
            consumers_removed,
        })
    }

    async fn drain_status(&self, deployment: &DeploymentPlan) -> anyhow::Result<DrainStatus> {
        self.topology.consumer_drain_status(deployment).await
    }

    async fn sweep_orphans(
        &self,
        active_deployments: &HashSet<Uuid>,
    ) -> anyhow::Result<Vec<String>> {
        self.workloads().sweep_orphans(active_deployments).await
    }

    fn shutdown_grace(&self) -> std::time::Duration {
        self.config.shutdown_grace
    }
}

/// The Kubernetes half of the actuator, borrowed from it.
///
/// Holds no messaging connection, which is what lets the whole cluster-facing
/// surface be driven by a fake command runner in tests.
pub(crate) struct Workloads<'a> {
    pub(crate) config: &'a K3sRuntimeConfig,
    pub(crate) kubectl: &'a dyn KubernetesCommandRunner,
}

impl Workloads<'_> {
    fn client(&self) -> Kubectl<'_> {
        Kubectl::new(self.kubectl, &self.config.namespace)
    }

    /// Creates the candidate's workloads at their baseline replica counts and
    /// waits for each rollout.
    pub(crate) async fn apply(
        &self,
        deployment: &DeploymentPlan,
    ) -> anyhow::Result<Vec<RunnerOutcome>> {
        let resources = render(deployment, &self.config.kubernetes)?;
        self.client().apply_json(&resources).await?;

        let mut outcomes: Vec<RunnerOutcome> = Vec::with_capacity(deployment.runners.len());
        for (index, runner) in deployment.runners.iter().enumerate() {
            let baseline = runner.replicas.baseline;
            let name = runner_workload_name(deployment.deployment_id, &runner.plan.tram_id);
            let failure = match self
                .client()
                .rollout_status(&name, self.config.rollout_timeout)
                .await?
            {
                Err(reason) => Some(reason),
                Ok(()) => match self.await_ready(deployment, runner, baseline).await {
                    Err(error) => Some(error.to_string()),
                    Ok(observation) => match &observation.status {
                        RunnerObservationStatus::Healthy => {
                            outcomes.push(RunnerOutcome {
                                runner_id: runner.plan.tram_id.clone(),
                                health: RunnerHealth::Healthy,
                                instances: observation.instances,
                            });
                            None
                        }
                        RunnerObservationStatus::Starting => Some(format!(
                            "`{name}` rolled out but only {} of {baseline} replicas are ready",
                            observation.ready_replicas
                        )),
                        RunnerObservationStatus::Failed { reason } => Some(reason.clone()),
                    },
                },
            };

            let Some(reason) = failure else {
                continue;
            };

            // Only this candidate's own resources are removed. Another
            // revision of the same world may still be serving under
            // different, revision-scoped names, and must not be touched.
            let reason = match self
                .remove_deployment_resources(deployment.deployment_id)
                .await
            {
                Ok(_) => reason,
                Err(error) => {
                    format!("{reason}; rollback could not remove every applied resource: {error}")
                }
            };
            let failed_runner = runner.plan.tram_id.clone();
            let rollback_reason =
                format!("deployment rolled back because runner `{failed_runner}` failed: {reason}");
            for outcome in &mut outcomes {
                outcome.health = RunnerHealth::failed(&rollback_reason);
                outcome.instances.clear();
            }
            outcomes.push(RunnerOutcome {
                runner_id: failed_runner,
                health: RunnerHealth::failed(&reason),
                instances: Vec::new(),
            });
            outcomes.extend(
                deployment
                    .runners
                    .iter()
                    .skip(index + 1)
                    .map(|not_started| RunnerOutcome {
                        runner_id: not_started.plan.tram_id.clone(),
                        health: RunnerHealth::failed(&rollback_reason),
                        instances: Vec::new(),
                    }),
            );
            return Ok(outcomes);
        }
        Ok(outcomes)
    }

    /// Applies the revision's router and waits for its rollout. A failed
    /// rollout is returned as an error; the caller aborts the candidate,
    /// which removes these resources with the rest of the revision.
    pub(crate) async fn start_router(
        &self,
        deployment: &DeploymentPlan,
        plan: &valle_core::workflow::WorkflowPlan,
    ) -> anyhow::Result<()> {
        let router = self.config.router.as_ref().ok_or_else(|| {
            anyhow::anyhow!(
                "deployment {} of `{}` has workflow routes, but no router image is configured; \
                 set VALLE_ROUTER_IMAGE to the digest-pinned control image",
                deployment.deployment_id,
                deployment.world_id
            )
        })?;
        let resources = super::router::render_router(
            deployment,
            plan,
            router,
            &self.config.namespace,
            &self.config.kubernetes.nats_url,
        )?;
        self.client().apply_json(&resources).await?;
        let name = super::router::router_name(deployment.deployment_id);
        self.client()
            .rollout_status(&name, self.config.rollout_timeout)
            .await?
            .map_err(|reason| anyhow::anyhow!("workflow router `{name}` did not start: {reason}"))
    }

    /// Restores each named runner's controller desired state and reports what
    /// is running.
    ///
    /// Applying the expected controller specification *is* the repair. Pods
    /// are never deleted or restarted here: replacing a replica is the
    /// Deployment's job, and doing it by hand would fight the controller.
    pub(crate) async fn converge(
        &self,
        deployment: &DeploymentPlan,
        targets: &[RunnerTarget],
    ) -> anyhow::Result<Vec<RunnerObservation>> {
        let rendered = render(deployment, &self.config.kubernetes)?;
        let items = index_by_name(&rendered);

        let mut observations = Vec::with_capacity(targets.len());
        for target in targets {
            observations.push(self.converge_runner(deployment, target, &items).await?);
        }
        Ok(observations)
    }

    async fn converge_runner(
        &self,
        deployment: &DeploymentPlan,
        target: &RunnerTarget,
        items: &BTreeMap<String, Value>,
    ) -> anyhow::Result<RunnerObservation> {
        let Some(runner) = deployment
            .runners
            .iter()
            .find(|runner| runner.plan.tram_id == target.runner_id)
        else {
            return Ok(failed_observation(
                target,
                format!(
                    "deployment {} has no runner `{}`",
                    deployment.deployment_id, target.runner_id
                ),
            ));
        };

        // A recorded runner pinned to a different plan than the stored
        // deployment carries is a state mismatch, not drift to repair.
        if let Some(digest) = &target.plan_digest
            && digest != runner.object.digest().hex()
        {
            return Ok(failed_observation(
                target,
                format!(
                    "runner `{}` is recorded against plan digest `{digest}` but the stored plan is `{}`",
                    target.runner_id,
                    runner.object.digest().hex()
                ),
            ));
        }

        let name = runner_workload_name(deployment.deployment_id, &target.runner_id);
        // Identity metadata cannot prove that the image, command,
        // environment, volumes, security context, sidecar, or immutable
        // service ConfigMap still matches the pinned plan. Server-side apply
        // is idempotent for a healthy runner and repairs every Valled-owned
        // field without touching sibling Deployments or individual pods.
        let expected = expected_resources(items, deployment, runner, target.desired_replicas)?;
        self.client().apply_json(&expected).await?;

        let document = self.client().get_optional("deployment", &name).await?;
        self.observation(deployment, runner, document, target.desired_replicas)
            .await
    }

    /// Observes a just-rolled-out runner until every pod reports ready.
    ///
    /// `kubectl rollout status` returns on the Deployment's own completion
    /// condition, which can land a moment before the per-container pod
    /// readiness this actuator insists on. Polling that short gap keeps a
    /// healthy service pod from being called a failed activation.
    async fn await_ready(
        &self,
        deployment: &DeploymentPlan,
        runner: &DeployedRunner,
        desired_replicas: u32,
    ) -> anyhow::Result<RunnerObservation> {
        let deadline = tokio::time::Instant::now() + self.config.rollout_timeout;
        loop {
            let observation = self.observe(deployment, runner, desired_replicas).await?;
            if !matches!(observation.status, RunnerObservationStatus::Starting)
                || tokio::time::Instant::now() >= deadline
            {
                return Ok(observation);
            }
            tokio::time::sleep(self.config.health_poll).await;
        }
    }

    /// Reads one runner's Deployment and its pods and maps them to a status.
    async fn observe(
        &self,
        deployment: &DeploymentPlan,
        runner: &DeployedRunner,
        desired_replicas: u32,
    ) -> anyhow::Result<RunnerObservation> {
        let name = runner_workload_name(deployment.deployment_id, &runner.plan.tram_id);
        let document = self.client().get_optional("deployment", &name).await?;
        self.observation(deployment, runner, document, desired_replicas)
            .await
    }

    async fn observation(
        &self,
        deployment: &DeploymentPlan,
        runner: &DeployedRunner,
        document: Option<Value>,
        desired_replicas: u32,
    ) -> anyhow::Result<RunnerObservation> {
        let runner_id = runner.plan.tram_id.clone();
        let name = runner_workload_name(deployment.deployment_id, &runner_id);
        let pods = self.pods(deployment.deployment_id, &runner_id).await?;
        let identity = identity_of(deployment, runner);
        let (ready_replicas, status) =
            observe_deployment(document.as_ref(), &pods, &identity, desired_replicas, &name);
        Ok(RunnerObservation {
            runner_id,
            desired_replicas,
            ready_replicas,
            status,
            instances: pods.instances,
        })
    }

    async fn pods(&self, deployment_id: Uuid, runner_id: &str) -> anyhow::Result<PodInventory> {
        let selector =
            format!("{LABEL_DEPLOYMENT_ID}={deployment_id},{LABEL_RUNNER_ID}={runner_id}");
        let listed = self
            .client()
            .get_json(&["pods", "--selector", &selector])
            .await?;
        Ok(pod_inventory(&listed, deployment_id, runner_id))
    }

    /// Removes exactly one deployment revision's Kubernetes resources.
    pub(crate) async fn remove_deployment_resources(
        &self,
        deployment_id: Uuid,
    ) -> anyhow::Result<Vec<String>> {
        let selector =
            format!("{LABEL_MANAGED_BY}={MANAGED_BY},{LABEL_DEPLOYMENT_ID}={deployment_id}");
        self.client()
            .delete_by_selector(MANAGED_KINDS, &selector)
            .await
    }

    /// Removes resources whose deployment id is no longer active.
    ///
    /// Scoped by deployment id and never by world id: an active revision and
    /// a draining one legitimately coexist for the same world, and sweeping
    /// by world would destroy whichever one this pass did not expect.
    pub(crate) async fn sweep_orphans(
        &self,
        active_deployments: &HashSet<Uuid>,
    ) -> anyhow::Result<Vec<String>> {
        let selector = format!("{LABEL_MANAGED_BY}={MANAGED_BY}");
        let listed = self
            .client()
            .get_json(&[MANAGED_KINDS, "--selector", &selector])
            .await?;
        let orphans = listed
            .get("items")
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or_default()
            .iter()
            .filter_map(owned_deployment_id)
            .filter(|deployment_id| !active_deployments.contains(deployment_id))
            .collect::<BTreeSet<_>>();

        let mut removed = Vec::new();
        for deployment_id in orphans {
            removed.extend(self.remove_deployment_resources(deployment_id).await?);
        }
        Ok(removed)
    }
}

fn identity_of(deployment: &DeploymentPlan, runner: &DeployedRunner) -> WorkloadIdentity {
    WorkloadIdentity {
        deployment_id: deployment.deployment_id,
        world_id: deployment.world_id.clone(),
        runner_id: runner.plan.tram_id.clone(),
        plan_digest: runner.object.digest().hex().to_owned(),
    }
}

fn failed_observation(target: &RunnerTarget, reason: String) -> RunnerObservation {
    RunnerObservation {
        runner_id: target.runner_id.clone(),
        desired_replicas: target.desired_replicas,
        ready_replicas: 0,
        status: RunnerObservationStatus::failed(reason),
        instances: Vec::new(),
    }
}

fn index_by_name(rendered: &Value) -> BTreeMap<String, Value> {
    rendered
        .get("items")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .filter_map(|item| {
            let name = item.pointer("/metadata/name").and_then(Value::as_str)?;
            Some((name.to_owned(), item.clone()))
        })
        .collect()
}

/// Extracts just this runner's rendered resources, at the live replica count.
///
/// Scoped to one runner on purpose: repairing a drifted runner must not
/// reapply — and so must not disturb — its healthy siblings.
fn expected_resources(
    items: &BTreeMap<String, Value>,
    deployment: &DeploymentPlan,
    runner: &DeployedRunner,
    desired_replicas: u32,
) -> anyhow::Result<Value> {
    let name = runner_workload_name(deployment.deployment_id, &runner.plan.tram_id);
    let mut workload = items
        .get(&name)
        .cloned()
        .ok_or_else(|| anyhow::anyhow!("rendered resources omitted Deployment `{name}`"))?;
    // The immutable plan renders the candidate's starting capacity; the live
    // target from PostgreSQL is what the controller must be converged onto.
    workload["spec"]["replicas"] = json!(desired_replicas);

    let mut resources = Vec::new();
    let config_map_name = crate::deploy::names::runner_config_map_name(
        deployment.deployment_id,
        &runner.plan.tram_id,
    );
    if let Some(config_map) = items.get(&config_map_name) {
        resources.push(config_map.clone());
    }
    resources.push(workload);
    Ok(json!({"apiVersion": "v1", "kind": "List", "items": resources}))
}
