use async_trait::async_trait;
use uuid::Uuid;

use crate::{
    deploy::runtime::{ExpectedInstance, InstanceProbe, RunnerOutcome, RuntimeCleanup},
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

    async fn probe_instance(&self, expected: &ExpectedInstance) -> anyhow::Result<InstanceProbe>;

    async fn prune_unexpected(
        &self,
        deployment_id: Uuid,
        expected_names: &[String],
    ) -> anyhow::Result<Vec<String>>;

    async fn sweep_orphans(
        &self,
        active_deployments: &std::collections::HashSet<Uuid>,
    ) -> anyhow::Result<Vec<String>>;

    fn instance_name(&self, world_id: &str, runner_id: &str, replica: u32) -> String;
}
