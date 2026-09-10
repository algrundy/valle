use async_trait::async_trait;
use uuid::Uuid;

use crate::{
    deploy::runtime::{
        DrainStatus, ExpectedInstance, InstanceProbe, RunnerHealth, RunnerOutcome, RuntimeActuator,
        RuntimeCleanup,
    },
    proto::deploy::DeploymentPlan,
};

/// Explicitly records that plans are published without launching a runtime.
pub struct PlanOnlyActuator;

#[async_trait]
impl RuntimeActuator for PlanOnlyActuator {
    fn kind(&self) -> &'static str {
        "plan-only"
    }

    async fn ensure_topology(&self, _deployment: &DeploymentPlan) -> anyhow::Result<()> {
        Ok(())
    }

    // Reports every runner healthy rather than failed: candidate promotion
    // now gates on `apply`'s outcomes, and a plan-only daemon's contract is
    // "plans are published, nothing real is started" rather than "actuation
    // always fails." Callers who need to know nothing is actually running
    // should check `kind() == "plan-only"`, not the outcome health.
    async fn apply(&self, deployment: &DeploymentPlan) -> anyhow::Result<Vec<RunnerOutcome>> {
        Ok(deployment
            .runners
            .iter()
            .map(|runner| RunnerOutcome {
                runner_id: runner.plan.tram_id.clone(),
                health: RunnerHealth::Healthy,
                instances: Vec::new(),
            })
            .collect())
    }

    async fn cleanup(&self, _deployment: &DeploymentPlan) -> anyhow::Result<RuntimeCleanup> {
        Ok(RuntimeCleanup::default())
    }

    async fn drain_status(&self, _deployment: &DeploymentPlan) -> anyhow::Result<DrainStatus> {
        Ok(DrainStatus {
            drained: true,
            runners: Vec::new(),
        })
    }

    async fn probe_instance(&self, expected: &ExpectedInstance) -> anyhow::Result<InstanceProbe> {
        Ok(InstanceProbe::Failed {
            instance_name: self.instance_name(
                expected.deployment_id,
                &expected.runner_id,
                expected.replica,
            ),
            reason: "no runtime actuator is configured".into(),
        })
    }

    async fn prune_unexpected(
        &self,
        _deployment_id: Uuid,
        _expected_names: &[String],
    ) -> anyhow::Result<Vec<String>> {
        Ok(Vec::new())
    }

    async fn sweep_orphans(
        &self,
        _active_deployments: &std::collections::HashSet<Uuid>,
    ) -> anyhow::Result<Vec<String>> {
        Ok(Vec::new())
    }

    fn instance_name(&self, deployment_id: Uuid, runner_id: &str, replica: u32) -> String {
        crate::deploy::runtime::docker::container_name(deployment_id, runner_id, replica)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn health_maps_to_recorded_status() {
        assert_eq!(RunnerHealth::Healthy.status(), "healthy");
        assert_eq!(RunnerHealth::Healthy.reason(), None);

        let failed = RunnerHealth::failed("image is missing");
        assert_eq!(failed.status(), "failed");
        assert_eq!(failed.reason(), Some("image is missing"));
    }
}
