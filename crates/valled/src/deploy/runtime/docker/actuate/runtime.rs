use std::collections::{BTreeSet, HashSet};

use async_trait::async_trait;
use uuid::Uuid;

use crate::{
    deploy::runtime::{
        DrainStatus, ExpectedInstance, InstanceProbe, RunnerHealth, RunnerOutcome, RuntimeActuator,
        RuntimeCleanup,
        docker::{
            aux::container_name,
            proto::{LABEL_DEPLOYMENT, LABEL_MANAGED_BY, MANAGED_BY},
        },
    },
    proto::deploy::DeploymentPlan,
};

use super::DockerActuator;

#[async_trait]
impl RuntimeActuator for DockerActuator {
    fn kind(&self) -> &'static str {
        "docker"
    }

    async fn ensure_topology(&self, deployment: &DeploymentPlan) -> anyhow::Result<()> {
        for runner in &deployment.runners {
            self.ensure_runner_topology(&runner.plan).await?;
        }
        Ok(())
    }

    async fn apply(&self, deployment: &DeploymentPlan) -> anyhow::Result<Vec<RunnerOutcome>> {
        self.require_runtime(&deployment.container.image).await?;
        // Only this deployment's own (candidate's) leftover containers from
        // a previous partial attempt are cleared here — never the whole
        // world's, since the currently active or draining revision for this
        // world may still be serving traffic under different container
        // names (container names are deployment-scoped precisely so this
        // can never collide with them).
        self.remove_deployment_containers(deployment.deployment_id)
            .await?;

        let mut outcomes = Vec::with_capacity(deployment.runners.len());
        for (runner_index, runner) in deployment.runners.iter().enumerate() {
            let mut instances = Vec::new();
            let mut failure = None;
            for replica in 0..runner.replicas.baseline {
                match self.start_replica(deployment, runner, replica).await {
                    Ok(instance) => instances.push(instance),
                    Err(error) => {
                        failure = Some(error.to_string());
                        break;
                    }
                }
            }
            if failure.is_none()
                && let Err(reason) = self.wait_for_health(deployment, runner, &instances).await
            {
                failure = Some(reason);
            }
            if let Some(mut reason) = failure {
                let names = outcomes
                    .iter()
                    .flat_map(|outcome: &RunnerOutcome| outcome.instances.iter())
                    .chain(instances.iter())
                    .map(|instance| instance.instance_name.clone())
                    .collect::<Vec<_>>();
                if let Err(cleanup_error) = self.remove(&names).await {
                    reason = format!(
                        "{reason}; rollback could not remove every started container: {cleanup_error}"
                    );
                }
                let failed_runner = runner.plan.tram_id.clone();
                let rollback_reason = format!(
                    "deployment rolled back because runner `{failed_runner}` failed: {reason}"
                );
                for outcome in &mut outcomes {
                    outcome.health = RunnerHealth::failed(&rollback_reason);
                    outcome.instances.clear();
                }
                outcomes.push(RunnerOutcome {
                    runner_id: failed_runner,
                    health: RunnerHealth::failed(&reason),
                    instances: Vec::new(),
                });
                outcomes.extend(deployment.runners.iter().skip(runner_index + 1).map(
                    |not_started| RunnerOutcome {
                        runner_id: not_started.plan.tram_id.clone(),
                        health: RunnerHealth::failed(&rollback_reason),
                        instances: Vec::new(),
                    },
                ));
                return Ok(outcomes);
            }
            outcomes.push(RunnerOutcome {
                runner_id: runner.plan.tram_id.clone(),
                health: RunnerHealth::Healthy,
                instances,
            });
        }
        Ok(outcomes)
    }

    async fn cleanup(&self, deployment: &DeploymentPlan) -> anyhow::Result<RuntimeCleanup> {
        let instances_removed = self
            .remove_deployment_containers(deployment.deployment_id)
            .await?;

        let consumers_removed = self.remove_deployment_topology(deployment).await?;

        Ok(RuntimeCleanup {
            instances_removed,
            consumers_removed,
        })
    }
    async fn probe_instance(&self, expected: &ExpectedInstance) -> anyhow::Result<InstanceProbe> {
        self.probe_expected_instance(expected).await
    }

    async fn repair_instance(
        &self,
        deployment: &DeploymentPlan,
        expected: &ExpectedInstance,
    ) -> anyhow::Result<crate::deploy::runtime::RunnerInstance> {
        anyhow::ensure!(
            deployment.deployment_id == expected.deployment_id
                && deployment.world_id == expected.world_id,
            "repair target does not belong to deployment {}",
            deployment.deployment_id
        );
        let runner = deployment
            .runners
            .iter()
            .find(|runner| runner.plan.tram_id == expected.runner_id)
            .ok_or_else(|| {
                anyhow::anyhow!(
                    "deployment {} has no runner `{}`",
                    deployment.deployment_id,
                    expected.runner_id
                )
            })?;
        anyhow::ensure!(
            expected.replica < expected.target_replicas,
            "replica {} is outside runner `{}` live target range 0..{}",
            expected.replica,
            expected.runner_id,
            expected.target_replicas
        );
        let maximum = runner.replicas.maximum()?;
        let minimum = runner.replicas.minimum()?;
        anyhow::ensure!(
            expected.target_replicas <= maximum,
            "target replicas {} for runner `{}` exceeds policy maximum {}",
            expected.target_replicas,
            expected.runner_id,
            maximum
        );
        anyhow::ensure!(
            expected.target_replicas >= minimum,
            "target replicas {} for runner `{}` is below policy minimum {}",
            expected.target_replicas,
            expected.runner_id,
            minimum
        );
        if let Some(digest) = &expected.plan_digest {
            anyhow::ensure!(
                digest == runner.object.digest().hex(),
                "repair plan digest does not match runner `{}`",
                expected.runner_id
            );
        }

        let instance_name = self.instance_name(
            expected.deployment_id,
            &expected.runner_id,
            expected.replica,
        );
        self.remove(std::slice::from_ref(&instance_name)).await?;
        let instance = self
            .start_replica(deployment, runner, expected.replica)
            .await?;
        self.wait_for_health(deployment, runner, std::slice::from_ref(&instance))
            .await
            .map_err(anyhow::Error::msg)?;
        Ok(instance)
    }

    async fn drain_status(&self, deployment: &DeploymentPlan) -> anyhow::Result<DrainStatus> {
        self.consumer_drain_status(deployment).await
    }

    async fn prune_unexpected(
        &self,
        deployment_id: Uuid,
        expected_names: &[String],
    ) -> anyhow::Result<Vec<String>> {
        let managed = format!("label={LABEL_MANAGED_BY}={MANAGED_BY}");
        let deployment = format!("label={LABEL_DEPLOYMENT}={deployment_id}");
        let output = self
            .docker(&[
                "ps",
                "--all",
                "--format",
                "{{.Names}}",
                "--filter",
                &managed,
                "--filter",
                &deployment,
            ])
            .await?;
        anyhow::ensure!(
            output.success,
            "could not inventory containers: {}",
            output.stderr
        );
        let expected = expected_names
            .iter()
            .map(String::as_str)
            .collect::<BTreeSet<_>>();
        let unexpected = output
            .stdout
            .lines()
            .map(str::trim)
            .filter(|name| !name.is_empty() && !expected.contains(name))
            .map(str::to_owned)
            .collect::<Vec<_>>();
        self.remove(&unexpected).await?;
        Ok(unexpected)
    }

    async fn sweep_orphans(
        &self,
        active_deployments: &HashSet<Uuid>,
    ) -> anyhow::Result<Vec<String>> {
        let managed = format!("label={LABEL_MANAGED_BY}={MANAGED_BY}");
        let output = self
            .docker(&[
                "ps",
                "--all",
                "--format",
                "{{.Names}}\t{{.Label \"valle.dev/deployment-id\"}}",
                "--filter",
                &managed,
            ])
            .await?;
        anyhow::ensure!(
            output.success,
            "could not inventory containers: {}",
            output.stderr
        );
        let orphans = output
            .stdout
            .lines()
            .filter_map(|line| {
                let (name, deployment) = line.split_once('\t').unwrap_or((line, ""));
                let active = Uuid::parse_str(deployment.trim())
                    .is_ok_and(|id| active_deployments.contains(&id));
                (!name.trim().is_empty() && !active).then(|| name.trim().to_owned())
            })
            .collect::<Vec<_>>();
        self.remove(&orphans).await?;
        Ok(orphans)
    }

    fn instance_name(&self, deployment_id: Uuid, runner_id: &str, replica: u32) -> String {
        container_name(deployment_id, runner_id, replica)
    }

    async fn list_replicas(
        &self,
        deployment_id: Uuid,
        runner_id: &str,
    ) -> anyhow::Result<Vec<u32>> {
        self.replica_indices(deployment_id, runner_id).await
    }

    async fn signal_stop(
        &self,
        deployment_id: Uuid,
        runner_id: &str,
        replica: u32,
    ) -> anyhow::Result<()> {
        let name = self.instance_name(deployment_id, runner_id, replica);
        self.signal_stop_named(&name).await
    }

    async fn remove_instance(
        &self,
        deployment_id: Uuid,
        runner_id: &str,
        replica: u32,
        force: bool,
    ) -> anyhow::Result<()> {
        let name = self.instance_name(deployment_id, runner_id, replica);
        self.remove_named(&name, force).await
    }

    fn shutdown_grace(&self) -> std::time::Duration {
        self.config.shutdown_grace
    }
}
