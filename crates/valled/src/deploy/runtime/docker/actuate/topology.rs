use std::collections::BTreeMap;
use std::time::Duration;

use valle_core::plans::{InputTransport, OutputTransport, SystemRunnerPlan};

use super::DockerActuator;
use crate::{
    deploy::runtime::{
        DrainStatus, RunnerDrainStatus,
        docker::{
            aux::{consumer_does_not_exist, consumer_info_not_found, stream_does_not_exist},
            proto::{RUNS_STREAM, STREAMS, StreamSpec},
        },
    },
    proto::deploy::DeploymentPlan,
};

struct RunnerTopology {
    input_subject: String,
    consumer_name: String,
}

impl RunnerTopology {
    fn from_plan(plan: &SystemRunnerPlan) -> anyhow::Result<Self> {
        let (input_subject, consumer_name) = match &plan.transport.input {
            InputTransport::Nats { subject, consumer } => (subject.clone(), consumer.clone()),
            InputTransport::Local => {
                anyhow::bail!(
                    "runner `{}` cannot be actuated with local input",
                    plan.tram_id
                )
            }
        };
        anyhow::ensure!(
            matches!(plan.transport.output, OutputTransport::Nats { .. }),
            "runner `{}` cannot be actuated with stdout output",
            plan.tram_id
        );
        Ok(Self {
            input_subject,
            consumer_name,
        })
    }
}

impl DockerActuator {
    pub(super) async fn ensure_runner_topology(
        &self,
        plan: &SystemRunnerPlan,
    ) -> anyhow::Result<()> {
        let topology = RunnerTopology::from_plan(plan)?;
        let mut streams = self.ensure_streams(STREAMS).await?;
        let runs = streams
            .remove(RUNS_STREAM)
            .ok_or_else(|| anyhow::anyhow!("stream specification omitted `{RUNS_STREAM}`"))?;
        runs.create_consumer(async_nats::jetstream::consumer::pull::Config {
            durable_name: Some(topology.consumer_name.clone()),
            filter_subject: topology.input_subject.clone(),
            ack_policy: async_nats::jetstream::consumer::AckPolicy::Explicit,
            ack_wait: Duration::from_secs(60),
            max_deliver: 5,
            ..Default::default()
        })
        .await
        .map_err(|error| {
            anyhow::anyhow!(
                "could not create consumer `{}` on `{}`: {error}",
                topology.consumer_name,
                topology.input_subject
            )
        })?;
        Ok(())
    }

    async fn ensure_streams(
        &self,
        specs: &[StreamSpec],
    ) -> anyhow::Result<BTreeMap<&'static str, async_nats::jetstream::stream::Stream>> {
        let mut streams = BTreeMap::new();
        for spec in specs {
            streams.insert(spec.name, self.ensure_stream(spec).await?);
        }
        Ok(streams)
    }

    async fn ensure_stream(
        &self,
        spec: &StreamSpec,
    ) -> anyhow::Result<async_nats::jetstream::stream::Stream> {
        let desired_subjects = spec
            .subjects
            .iter()
            .map(|subject| (*subject).to_owned())
            .collect::<Vec<_>>();

        let create_config = async_nats::jetstream::stream::Config {
            name: spec.name.to_owned(),
            subjects: desired_subjects.clone(),
            retention: spec.retention,
            max_age: self.config.stream_max_age,
            ..Default::default()
        };

        let jetstream = self.jetstream.as_ref().ok_or_else(|| {
            anyhow::anyhow!("NATS JetStream client is not connected on this actuator")
        })?;

        let mut stream = jetstream
            .get_or_create_stream(create_config)
            .await
            .map_err(|error| {
                anyhow::anyhow!("could not get or create stream `{}`: {error}", spec.name)
            })?;

        // `get_or_create_stream` does not update an existing stream.
        let existing = stream
            .info()
            .await
            .map_err(|error| anyhow::anyhow!("could not inspect stream `{}`: {error}", spec.name))?
            .config
            .clone();

        let needs_update = existing.subjects != desired_subjects
            || existing.retention != spec.retention
            || existing.max_age != self.config.stream_max_age;

        if needs_update {
            // Preserve settings we don't explicitly own.
            let mut updated = existing;
            updated.subjects = desired_subjects;
            updated.retention = spec.retention;
            updated.max_age = self.config.stream_max_age;

            jetstream.update_stream(&updated).await.map_err(|error| {
                anyhow::anyhow!("could not update stream `{}`: {error}", spec.name)
            })?;

            // Refresh the handle's cached information.
            stream.info().await.map_err(|error| {
                anyhow::anyhow!(
                    "stream `{}` was updated but could not be refreshed: {error}",
                    spec.name
                )
            })?;
        }

        Ok(stream)
    }

    pub(super) async fn remove_deployment_topology(
        &self,
        deployment: &DeploymentPlan,
    ) -> anyhow::Result<Vec<String>> {
        let Some(jetstream) = &self.jetstream else {
            anyhow::ensure!(
                !deployment.runners.iter().any(|runner| matches!(
                    runner.plan.transport.input,
                    InputTransport::Nats { .. }
                )),
                "cannot clean up NATS consumers for deployment {} without JetStream",
                deployment.deployment_id
            );

            return Ok(Vec::new());
        };

        let stream = match jetstream.get_stream(RUNS_STREAM).await {
            Ok(stream) => stream,
            Err(error) if stream_does_not_exist(&error) => {
                return Ok(Vec::new());
            }
            Err(error) => {
                anyhow::bail!("could not inspect stream `{RUNS_STREAM}` during cleanup: {error}");
            }
        };

        let mut consumers_removed = Vec::new();

        for runner in &deployment.runners {
            let InputTransport::Nats { consumer, .. } = &runner.plan.transport.input else {
                continue;
            };

            match stream.delete_consumer(&consumer).await {
                Ok(_) => consumers_removed.push(consumer.clone()),
                Err(error) if consumer_does_not_exist(&error) => {
                    // Already removed is success: undeploy remains idempotent.
                }
                Err(error) => {
                    anyhow::bail!("could not delete consumer `{consumer}`: {error}");
                }
            }
        }

        Ok(consumers_removed)
    }

    pub(super) async fn consumer_drain_status(
        &self,
        deployment: &DeploymentPlan,
    ) -> anyhow::Result<DrainStatus> {
        let Some(jetstream) = &self.jetstream else {
            return Ok(DrainStatus {
                drained: true,
                runners: Vec::new(),
            });
        };

        let stream = match jetstream.get_stream(RUNS_STREAM).await {
            Ok(stream) => stream,
            Err(error) if stream_does_not_exist(&error) => {
                return Ok(DrainStatus {
                    drained: true,
                    runners: Vec::new(),
                });
            }
            Err(error) => {
                anyhow::bail!("could not inspect stream `{RUNS_STREAM}` while draining: {error}");
            }
        };

        let mut runners = Vec::new();
        let mut drained = true;

        for runner in &deployment.runners {
            let InputTransport::Nats { consumer, .. } = &runner.plan.transport.input else {
                continue;
            };

            match stream.consumer_info(consumer).await {
                Ok(info) => {
                    if info.num_pending != 0 || info.num_ack_pending != 0 {
                        drained = false;
                    }
                    runners.push(RunnerDrainStatus {
                        runner_id: runner.plan.tram_id.clone(),
                        num_pending: info.num_pending,
                        num_ack_pending: info.num_ack_pending,
                        error: None,
                    });
                }
                // Already removed by a previous partial drain pass: nothing
                // left to wait for on this runner.
                Err(error) if consumer_info_not_found(&error) => {
                    runners.push(RunnerDrainStatus {
                        runner_id: runner.plan.tram_id.clone(),
                        num_pending: 0,
                        num_ack_pending: 0,
                        error: None,
                    });
                }
                Err(error) => {
                    drained = false;
                    runners.push(RunnerDrainStatus {
                        runner_id: runner.plan.tram_id.clone(),
                        num_pending: 0,
                        num_ack_pending: 0,
                        error: Some(error.to_string()),
                    });
                }
            }
        }

        Ok(DrainStatus { drained, runners })
    }
}
