mod containers;
mod health;
mod runtime;
mod topology;

use tokio::process::Command;

use super::{config::DockerRuntimeConfig, proto::DockerOutput};

pub struct DockerActuator {
    pub(super) config: DockerRuntimeConfig,
    pub(super) jetstream: Option<async_nats::jetstream::Context>,
}

impl DockerActuator {
    pub async fn connect(config: DockerRuntimeConfig) -> anyhow::Result<Self> {
        let client = async_nats::connect(&config.control_nats_url)
            .await
            .map_err(|error| {
                anyhow::anyhow!(
                    "could not reach NATS at {} to create topology: {error}",
                    config.control_nats_url
                )
            })?;
        Ok(Self::with_jetstream(
            config,
            async_nats::jetstream::new(client),
        ))
    }

    pub fn with_jetstream(
        config: DockerRuntimeConfig,
        jetstream: async_nats::jetstream::Context,
    ) -> Self {
        Self {
            config,
            jetstream: Some(jetstream),
        }
    }

    pub async fn control_connect() -> anyhow::Result<Self> {
        let config = DockerRuntimeConfig::control_from_environment();
        let jetstream = match async_nats::connect(&config.control_nats_url).await {
            Ok(client) => Some(async_nats::jetstream::new(client)),
            Err(error) => {
                tracing::debug!("NATS not available for control actuator: {error}");
                None
            }
        };
        Ok(Self { config, jetstream })
    }

    pub fn control_from_environment() -> Self {
        Self {
            config: DockerRuntimeConfig::control_from_environment(),
            jetstream: None,
        }
    }

    pub(super) async fn docker(&self, arguments: &[&str]) -> anyhow::Result<DockerOutput> {
        let output = Command::new(&self.config.docker_binary)
            .args(arguments)
            .output()
            .await
            .map_err(|error| {
                anyhow::anyhow!(
                    "could not run `{} {}`: {error}",
                    self.config.docker_binary,
                    arguments.join(" ")
                )
            })?;
        Ok(DockerOutput {
            success: output.status.success(),
            stdout: String::from_utf8_lossy(&output.stdout).trim().to_owned(),
            stderr: String::from_utf8_lossy(&output.stderr).trim().to_owned(),
        })
    }
}
