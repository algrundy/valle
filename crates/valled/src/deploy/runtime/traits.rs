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

    /// Lists the replica indices of one runner's currently existing
    /// instances (running or not), used by ordinary scale-down to find
    /// replicas above the live desired count that need graceful retirement.
    async fn list_replicas(
        &self,
        _deployment_id: Uuid,
        runner_id: &str,
    ) -> anyhow::Result<Vec<u32>> {
        anyhow::bail!(
            "{} actuator does not support listing replicas of `{runner_id}`",
            self.kind()
        )
    }

    /// Sends a graceful stop signal (SIGTERM) to one replica without
    /// removing it. Must tolerate the replica already being gone.
    async fn signal_stop(
        &self,
        _deployment_id: Uuid,
        runner_id: &str,
        replica: u32,
    ) -> anyhow::Result<()> {
        anyhow::bail!(
            "{} actuator does not support graceful stop of `{runner_id}` replica {replica}",
            self.kind()
        )
    }

    /// Removes one replica's instance. `force` skips waiting for the
    /// process to have exited on its own and is only used once the
    /// shutdown deadline (`shutdown_grace`) has expired.
    async fn remove_instance(
        &self,
        _deployment_id: Uuid,
        runner_id: &str,
        replica: u32,
        _force: bool,
    ) -> anyhow::Result<()> {
        anyhow::bail!(
            "{} actuator does not support removing `{runner_id}` replica {replica}",
            self.kind()
        )
    }

    /// How long ordinary scale-down waits for a retiring replica to stop on
    /// its own (SIGTERM, drain in-flight work) before forcing removal.
    fn shutdown_grace(&self) -> std::time::Duration {
        std::time::Duration::from_secs(30)
    }
}
