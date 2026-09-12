use uuid::Uuid;

use crate::{
    deploy::runtime::{RunnerInstance, docker::container_name},
    proto::deploy::{DeployedRunner, DeploymentPlan},
};

use super::DockerActuator;
use crate::deploy::runtime::docker::{
    env::{EnvironmentFile, WorkerEnvironment, service_identity_mount},
    proto::{
        LABEL_DEPLOYMENT, LABEL_MANAGED_BY, LABEL_PLAN_DIGEST, LABEL_REPLICA, LABEL_RUNNER,
        LABEL_WORLD, MANAGED_BY,
    },
};

struct ContainerSelector {
    filters: Vec<String>,
}

impl ContainerSelector {
    fn world(world_id: &str) -> Self {
        Self::managed(LABEL_WORLD, world_id)
    }

    fn deployment(deployment_id: Uuid) -> Self {
        Self::managed(LABEL_DEPLOYMENT, &deployment_id.to_string())
    }

    fn managed(label: &str, value: &str) -> Self {
        Self {
            filters: vec![
                format!("label={LABEL_MANAGED_BY}={MANAGED_BY}"),
                format!("label={label}={value}"),
            ],
        }
    }

    fn arguments(&self, format: &str) -> Vec<String> {
        let mut arguments = vec![
            "ps".into(),
            "--all".into(),
            "--format".into(),
            format.into(),
        ];
        for filter in &self.filters {
            arguments.extend(["--filter".into(), filter.clone()]);
        }
        arguments
    }
}

impl DockerActuator {
    pub(super) async fn require_runtime(&self, image: &str) -> anyhow::Result<()> {
        let image_check = self.docker(&["image", "inspect", image]).await?;
        anyhow::ensure!(
            image_check.success,
            "worker image `{image}` is not present locally; build it first"
        );
        let network_check = self
            .docker(&["network", "inspect", &self.config.network])
            .await?;
        anyhow::ensure!(
            network_check.success,
            "Docker network `{}` does not exist; start the local Compose infrastructure first",
            self.config.network
        );
        Ok(())
    }

    pub(super) async fn start_replica(
        &self,
        deployment: &DeploymentPlan,
        runner: &DeployedRunner,
        replica: u32,
    ) -> anyhow::Result<RunnerInstance> {
        let instance_name = container_name(deployment.deployment_id, &runner.plan.tram_id, replica);
        let environment =
            WorkerEnvironment::new(&self.config, deployment, runner, &instance_name, replica)?;
        let environment_file = EnvironmentFile::write(&instance_name, &environment)?;
        let service_identity_mount = service_identity_mount(&self.config, runner)?;
        let labels = [
            format!("{LABEL_MANAGED_BY}={MANAGED_BY}"),
            format!("{LABEL_DEPLOYMENT}={}", deployment.deployment_id),
            format!("{LABEL_WORLD}={}", deployment.world_id),
            format!("{LABEL_RUNNER}={}", runner.plan.tram_id),
            format!("{LABEL_REPLICA}={replica}"),
            format!("{LABEL_PLAN_DIGEST}={}", runner.object.digest().hex()),
        ];
        let mut arguments = vec![
            "run".into(),
            "--detach".into(),
            "--name".into(),
            instance_name.clone(),
            "--network".into(),
            self.config.network.clone(),
            "--restart".into(),
            "unless-stopped".into(),
            "--env-file".into(),
            environment_file.path.display().to_string(),
        ];
        if let Some(mount) = service_identity_mount {
            arguments.extend(["--mount".into(), mount]);
        }
        for label in labels {
            arguments.extend(["--label".into(), label]);
        }
        arguments.push(deployment.container.image.clone());
        arguments.extend(deployment.container.args.iter().cloned());
        let borrowed = arguments.iter().map(String::as_str).collect::<Vec<_>>();
        let output = self.docker(&borrowed).await?;
        drop(environment_file);
        anyhow::ensure!(
            output.success,
            "could not start `{instance_name}`: {}",
            output.stderr
        );
        Ok(RunnerInstance {
            replica,
            instance_id: output.stdout,
            instance_name,
        })
    }

    pub(crate) async fn remove(&self, names: &[String]) -> anyhow::Result<()> {
        for name in names {
            self.remove_named(name, true).await?;
        }
        Ok(())
    }

    /// Removes one named container. `force` skips waiting for the process
    /// to have exited on its own; ordinary graceful scale-down only forces
    /// removal once its shutdown deadline has expired.
    pub(crate) async fn remove_named(&self, name: &str, force: bool) -> anyhow::Result<()> {
        let output = if force {
            self.docker(&["rm", "--force", name]).await?
        } else {
            self.docker(&["rm", name]).await?
        };
        if !output.success && !output.stderr.contains("No such container") {
            anyhow::bail!(
                "could not remove managed container `{name}`: {}",
                output.stderr
            );
        }
        Ok(())
    }

    /// Sends SIGTERM to one named container without removing it. Tolerates
    /// the container already being gone or already stopped.
    pub(crate) async fn signal_stop_named(&self, name: &str) -> anyhow::Result<()> {
        let output = self
            .docker(&["kill", "--signal", "SIGTERM", name])
            .await?;
        if !output.success
            && !output.stderr.contains("No such container")
            && !output.stderr.contains("is not running")
        {
            anyhow::bail!("could not signal container `{name}`: {}", output.stderr);
        }
        Ok(())
    }

    /// Replica indices of a runner's currently existing (running or not)
    /// managed containers, read back from the label attached at start time
    /// rather than parsed out of the container name.
    pub(crate) async fn replica_indices(
        &self,
        deployment_id: Uuid,
        runner_id: &str,
    ) -> anyhow::Result<Vec<u32>> {
        let managed = format!("label={LABEL_MANAGED_BY}={MANAGED_BY}");
        let deployment = format!("label={LABEL_DEPLOYMENT}={deployment_id}");
        let runner = format!("label={LABEL_RUNNER}={runner_id}");
        let output = self
            .docker(&[
                "ps",
                "--all",
                "--format",
                &format!("{{{{.Label \"{LABEL_REPLICA}\"}}}}"),
                "--filter",
                &managed,
                "--filter",
                &deployment,
                "--filter",
                &runner,
            ])
            .await?;
        anyhow::ensure!(
            output.success,
            "could not inventory replicas of `{runner_id}`: {}",
            output.stderr
        );
        output
            .stdout
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .map(|line| {
                line.parse::<u32>().map_err(|error| {
                    anyhow::anyhow!("unreadable replica label `{line}` on `{runner_id}`: {error}")
                })
            })
            .collect()
    }

    async fn selected_containers(
        &self,
        selector: ContainerSelector,
    ) -> anyhow::Result<Vec<String>> {
        let arguments = selector.arguments("{{.Names}}");
        let borrowed = arguments.iter().map(String::as_str).collect::<Vec<_>>();
        let output = self.docker(&borrowed).await?;
        anyhow::ensure!(
            output.success,
            "could not inventory managed containers: {}",
            output.stderr
        );
        Ok(output
            .stdout
            .lines()
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .map(str::to_owned)
            .collect())
    }

    pub async fn remove_world_containers(&self, world_id: &str) -> anyhow::Result<Vec<String>> {
        let names = self
            .selected_containers(ContainerSelector::world(world_id))
            .await?;
        self.remove(&names).await?;
        Ok(names)
    }

    pub async fn remove_deployment_containers(
        &self,
        deployment_id: Uuid,
    ) -> anyhow::Result<Vec<String>> {
        let names = self
            .selected_containers(ContainerSelector::deployment(deployment_id))
            .await?;
        self.remove(&names).await?;
        Ok(names)
    }
}
