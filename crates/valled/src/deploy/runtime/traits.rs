use async_trait::async_trait;
use uuid::Uuid;

use crate::{
    deploy::runtime::{
        DrainStatus, ExpectedInstance, InstanceProbe, RunnerInstance, RunnerOutcome, RuntimeCleanup,
    },
    proto::deploy::DeploymentPlan,
};

/// Runtime-independent operations needed to launch, remove, and reconcile a
/// published deployment.
#[async_trait]
pub trait RuntimeActuator: Send + Sync {
    fn kind(&self) -> &'static str;

    async fn ensure_topology(&self, deployment: &DeploymentPlan) -> anyhow::Result<()>;

    async fn apply(&self, deployment: &DeploymentPlan) -> anyhow::Result<Vec<RunnerOutcome>>;

    async fn cleanup(&self, deployment: &DeploymentPlan) -> anyhow::Result<RuntimeCleanup>;

    /// Reports whether a draining deployment's consumers have finished
    /// delivering and acknowledging every in-flight message. Called
    /// repeatedly until `drained` is true; must never destroy anything
    /// itself.
    async fn drain_status(&self, deployment: &DeploymentPlan) -> anyhow::Result<DrainStatus>;

    async fn probe_instance(&self, expected: &ExpectedInstance) -> anyhow::Result<InstanceProbe>;

    /// Converges one expected replica without disturbing healthy siblings.
    /// Implementations must replace only the named deployment/runner/replica
    /// and return after the replacement meets the runtime health bar.
    async fn repair_instance(
        &self,
        _deployment: &DeploymentPlan,
        expected: &ExpectedInstance,
    ) -> anyhow::Result<RunnerInstance> {
        anyhow::bail!(
            "{} actuator does not support surgical repair of `{}`",
            self.kind(),
            self.instance_name(
                expected.deployment_id,
                &expected.runner_id,
                expected.replica
            )
        )
    }

    async fn prune_unexpected(
        &self,
        deployment_id: Uuid,
        expected_names: &[String],
    ) -> anyhow::Result<Vec<String>>;

    async fn sweep_orphans(
        &self,
        active_deployments: &std::collections::HashSet<Uuid>,
    ) -> anyhow::Result<Vec<String>>;

    fn instance_name(&self, deployment_id: Uuid, runner_id: &str, replica: u32) -> String;
}
