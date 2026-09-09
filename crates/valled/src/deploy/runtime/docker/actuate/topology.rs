use std::collections::BTreeMap;
use std::time::Duration;

use valle_core::plans::{InputTransport, OutputTransport, SystemRunnerPlan};

use super::DockerActuator;
use crate::deploy::runtime::docker::proto::{RUNS_STREAM, STREAMS, StreamSpec};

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
        let jetstream = self.jetstream.as_ref().ok_or_else(|| {
            anyhow::anyhow!("NATS JetStream client is not connected on this actuator")
        })?;
        jetstream
            .get_or_create_stream(async_nats::jetstream::stream::Config {
                name: spec.name.to_owned(),
                subjects: spec
                    .subjects
                    .iter()
                    .map(|subject| (*subject).to_owned())
                    .collect(),
                retention: spec.retention,
                max_age: self.config.stream_max_age,
                ..Default::default()
            })
            .await
            .map_err(|error| anyhow::anyhow!("could not create stream `{}`: {error}", spec.name))
    }
}
