use serde_json::Value;

use crate::{
    deploy::runtime::{ExpectedInstance, InstanceProbe, RunnerInstance, docker::container_name},
    proto::deploy::{DeployedRunner, DeploymentPlan},
};

use super::DockerActuator;
use crate::deploy::runtime::docker::aux::verify_managed_labels;

impl DockerActuator {
    pub(super) async fn wait_for_health(
        &self,
        deployment: &DeploymentPlan,
        runner: &DeployedRunner,
        instances: &[RunnerInstance],
    ) -> Result<(), String> {
        let deadline = tokio::time::Instant::now() + self.config.health_timeout;
        loop {
            let mut pending = Vec::new();
            for instance in instances {
                let expected = ExpectedInstance {
                    deployment_id: deployment.deployment_id,
                    world_id: deployment.world_id.clone(),
                    runner_id: runner.plan.tram_id.clone(),
                    replica: instance.replica,
                    target_replicas: runner.replicas.baseline,
                    plan_digest: Some(runner.object.digest().hex().to_owned()),
                };
                match self.probe_expected_instance(&expected).await {
                    Ok(InstanceProbe::Healthy { .. }) => {}
                    Ok(InstanceProbe::Pending { .. }) => {
                        pending.push(instance.instance_name.clone())
                    }
                    Ok(InstanceProbe::Failed { reason, .. }) => {
                        return Err(format!("{} {reason}", instance.instance_name));
                    }
                    Err(error) => return Err(format!("{} {error}", instance.instance_name)),
                }
            }
            if pending.is_empty() {
                return Ok(());
            }
            if tokio::time::Instant::now() >= deadline {
                return Err(format!(
                    "{} did not become healthy within {} seconds",
                    pending.join(", "),
                    self.config.health_timeout.as_secs()
                ));
            }
            tokio::time::sleep(self.config.health_poll).await;
        }
    }

    pub async fn probe_expected_instance(
        &self,
        expected: &ExpectedInstance,
    ) -> anyhow::Result<InstanceProbe> {
        let instance_name = container_name(
            expected.deployment_id,
            &expected.runner_id,
            expected.replica,
        );
        let output = match self.docker(&["inspect", &instance_name]).await {
            Ok(output) if output.success => output,
            Ok(output) => {
                return Ok(InstanceProbe::Failed {
                    instance_name,
                    reason: format!("could not be inspected: {}", output.stderr),
                });
            }
            Err(error) => {
                return Ok(InstanceProbe::Failed {
                    instance_name,
                    reason: error.to_string(),
                });
            }
        };
        let inspected: Value = match serde_json::from_str(&output.stdout) {
            Ok(value) => value,
            Err(_) => {
                return Ok(InstanceProbe::Failed {
                    instance_name,
                    reason: "produced unreadable inspect output".into(),
                });
            }
        };
        let Some(container) = inspected.get(0) else {
            return Ok(InstanceProbe::Failed {
                instance_name,
                reason: "has no container state".into(),
            });
        };
        if let Err(reason) = verify_managed_labels(container, expected) {
            return Ok(InstanceProbe::Failed {
                instance_name,
                reason,
            });
        }
        let Some(state) = container.get("State") else {
            return Ok(InstanceProbe::Failed {
                instance_name,
                reason: "has no container state".into(),
            });
        };
        let instance_id = container
            .get("Id")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        if !state
            .get("Running")
            .and_then(Value::as_bool)
            .unwrap_or(false)
        {
            let code = state.get("ExitCode").and_then(Value::as_i64).unwrap_or(-1);
            let logs = self.log_tail(&instance_name).await;
            return Ok(InstanceProbe::Failed {
                instance_name,
                reason: format!("exited with code {code}: {logs}"),
            });
        }
        match state
            .get("Health")
            .and_then(|health| health.get("Status"))
            .and_then(Value::as_str)
        {
            Some("healthy") => Ok(InstanceProbe::Healthy {
                instance_id,
                instance_name,
            }),
            Some("unhealthy") => Ok(InstanceProbe::Failed {
                reason: format!("is unhealthy: {}", self.log_tail(&instance_name).await),
                instance_name,
            }),
            Some(_) => Ok(InstanceProbe::Pending {
                instance_id,
                instance_name,
            }),
            None => match self
                .docker(&["exec", &instance_name, "vworker", "health"])
                .await
            {
                Ok(output) if output.success => Ok(InstanceProbe::Healthy {
                    instance_id,
                    instance_name,
                }),
                _ => Ok(InstanceProbe::Pending {
                    instance_id,
                    instance_name,
                }),
            },
        }
    }

    async fn log_tail(&self, instance_name: &str) -> String {
        match self.docker(&["logs", "--tail", "20", instance_name]).await {
            Ok(output) if !output.stderr.is_empty() => output.stderr,
            Ok(output) if !output.stdout.is_empty() => output.stdout,
            Ok(_) => "no container output".into(),
            Err(error) => error.to_string(),
        }
    }
}
