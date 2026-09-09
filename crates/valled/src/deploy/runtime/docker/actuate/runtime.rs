use std::collections::{BTreeSet, HashSet};

use async_trait::async_trait;
use uuid::Uuid;
use valle_core::plans::InputTransport;

use crate::{
    deploy::runtime::{
        ExpectedInstance, InstanceProbe, RunnerHealth, RunnerOutcome, RuntimeActuator,
        RuntimeCleanup,
        docker::{
            aux::{consumer_does_not_exist, container_name, stream_does_not_exist},
            proto::{LABEL_DEPLOYMENT, LABEL_MANAGED_BY, MANAGED_BY, RUNS_STREAM},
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
        self.remove_world_containers(&deployment.world_id).await?;

        let mut outcomes = Vec::with_capacity(deployment.runners.len());
        for (runner_index, runner) in deployment.runners.iter().enumerate() {
            let mut instances = Vec::new();
            let mut failure = None;
            for replica in 0..runner.desired_replicas {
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
        let Some(jetstream) = &self.jetstream else {
            anyhow::ensure!(
                !deployment.runners.iter().any(|runner| matches!(
                    runner.plan.transport.input,
                    InputTransport::Nats { .. }
                )),
                "cannot clean up NATS consumers for deployment {} without JetStream",
                deployment.deployment_id
            );
            return Ok(RuntimeCleanup {
                instances_removed,
                consumers_removed: Vec::new(),
            });
        };
        let stream = match jetstream.get_stream(RUNS_STREAM).await {
            Ok(stream) => Some(stream),
            Err(error) if stream_does_not_exist(&error) => None,
            Err(error) => anyhow::bail!("could not inspect stream `{RUNS_STREAM}`: {error}"),
        };
        let mut consumers_removed = Vec::new();
        if let Some(stream) = stream {
            for runner in &deployment.runners {
                let InputTransport::Nats { consumer, .. } = &runner.plan.transport.input else {
                    continue;
                };
                match stream.delete_consumer(consumer).await {
                    Ok(_) => consumers_removed.push(consumer.clone()),
                    Err(error) if consumer_does_not_exist(&error) => {}
                    Err(error) => anyhow::bail!("could not delete consumer `{consumer}`: {error}"),
                }
            }
        }
        Ok(RuntimeCleanup {
            instances_removed,
            consumers_removed,
        })
    }

    async fn probe_instance(&self, expected: &ExpectedInstance) -> anyhow::Result<InstanceProbe> {
        self.probe_expected_instance(expected).await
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

    fn instance_name(&self, world_id: &str, runner_id: &str, replica: u32) -> String {
        container_name(world_id, runner_id, replica)
    }
}
