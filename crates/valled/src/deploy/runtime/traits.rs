use async_trait::async_trait;

use crate::{
    deploy::runtime::{
        DrainStatus, RunnerObservation, RunnerOutcome, RunnerTarget, RuntimeCleanup,
    },
    proto::deploy::DeploymentPlan,
};

/// Runtime-independent operations needed to launch, converge, and remove a
/// published deployment.
///
/// The contract is controller-shaped, not container-shaped: an actuator
/// declares one workload per runner and then converges and observes it.
/// Replacing an individual replica is the underlying controller's job, never
/// this trait's.
#[async_trait]
pub trait RuntimeActuator: Send + Sync {
    fn kind(&self) -> &'static str;

    async fn ensure_topology(&self, deployment: &DeploymentPlan) -> anyhow::Result<()>;

    /// Creates the candidate's workloads at their baseline replica counts and
    /// waits for each one's initial readiness.
    async fn apply(&self, deployment: &DeploymentPlan) -> anyhow::Result<Vec<RunnerOutcome>>;

    /// Starts the workflow router for a routed candidate, pinned to `plan`,
    /// and waits for its rollout. Its resources belong to the deployment
    /// revision, so `cleanup` removes them. A runtime that cannot run a
    /// router must refuse, so a routed deployment never promotes without one.
    async fn start_router(
        &self,
        deployment: &DeploymentPlan,
        _plan: &valle_core::workflow::WorkflowPlan,
    ) -> anyhow::Result<()> {
        anyhow::bail!(
            "the {} runtime cannot start a workflow router for deployment {}",
            self.kind(),
            deployment.deployment_id
        )
    }

    /// Converges every named runner onto its live desired replica count,
    /// restores immutable specification drift, and reports what is running
    /// now. This is ordinary reconciliation: it must never delete or restart
    /// individual replicas as routine repair.
    async fn converge(
        &self,
        deployment: &DeploymentPlan,
        targets: &[RunnerTarget],
    ) -> anyhow::Result<Vec<RunnerObservation>>;

    /// Removes this deployment revision's runtime resources and its NATS
    /// consumers. Already-absent resources count as successful cleanup.
    async fn cleanup(&self, deployment: &DeploymentPlan) -> anyhow::Result<RuntimeCleanup>;

    /// Reports whether a draining deployment's consumers have finished
    /// delivering and acknowledging every in-flight message. Called
    /// repeatedly until `drained` is true; must never destroy anything
    /// itself.
    async fn drain_status(&self, deployment: &DeploymentPlan) -> anyhow::Result<DrainStatus>;

    /// Removes resources belonging to deployment ids that are no longer
    /// active in PostgreSQL. Never sweeps by world id: an active and a
    /// draining revision of one world legitimately coexist.
    async fn sweep_orphans(
        &self,
        active_deployments: &std::collections::HashSet<uuid::Uuid>,
    ) -> anyhow::Result<Vec<String>>;

    /// How long a retiring replica is given to stop on its own (SIGTERM,
    /// drain in-flight work) before the runtime forces it away.
    fn shutdown_grace(&self) -> std::time::Duration {
        std::time::Duration::from_secs(30)
    }
}
