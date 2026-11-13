//! Deployment-scoped NATS JetStream topology, shared by every runtime.
//!
//! Streams are process-wide and shared by all deployments; only the durable
//! consumers are deployment-scoped. Deployment cleanup therefore removes
//! consumers and never a stream.
//!
//! Deliberately separate from the runtime-status topology in
//! `transport::runtime_events`: that one carries observations *out* of a
//! worker, while this one carries units of work *in*.

use std::{collections::BTreeMap, time::Duration};

use async_nats::jetstream::stream::RetentionPolicy;
use valle_core::plans::{InputTransport, OutputTransport, SystemRunnerPlan};

use crate::{
    deploy::runtime::{DrainStatus, RunnerDrainStatus},
    proto::deploy::DeploymentPlan,
};

pub const RUNS_STREAM: &str = "VALLE_RUNS";
pub const COMMANDS_STREAM: &str = "VALLE_COMMANDS";
pub const DEAD_LETTER_STREAM: &str = "VALLE_RUN_DLQ";
pub const AUDIT_STREAM: &str = "VALLE_AUDIT_V3";

#[derive(Clone)]
struct StreamSpec {
    name: &'static str,
    subjects: &'static [&'static str],
    retention: RetentionPolicy,
    discard: async_nats::jetstream::stream::DiscardPolicy,
    max_age_zero: bool,
}

const STREAMS: &[StreamSpec] = &[
    StreamSpec {
        name: RUNS_STREAM,
        subjects: &["valle.deployments.*.runners.*.runs"],
        retention: RetentionPolicy::WorkQueue,
        discard: async_nats::jetstream::stream::DiscardPolicy::New,
        max_age_zero: true,
    },
    StreamSpec {
        name: COMMANDS_STREAM,
        subjects: &["valle.deployments.*.runners.*.commands"],
        retention: RetentionPolicy::Limits,
        discard: async_nats::jetstream::stream::DiscardPolicy::New,
        max_age_zero: true,
    },
    StreamSpec {
        name: DEAD_LETTER_STREAM,
        subjects: &[
            "valle.deployments.*.runners.*.runs.dead",
            "valle.deployments.*.runners.*.commands.dead",
        ],
        retention: RetentionPolicy::Limits,
        discard: async_nats::jetstream::stream::DiscardPolicy::New,
        max_age_zero: false,
    },
    // Page-index requests wait here, durably, for the indexing consumer.
    StreamSpec {
        name: valle_core::workflow::PAGE_INDEX_STREAM,
        subjects: &[valle_core::workflow::PAGE_INDEX_SUBJECT_WILDCARD],
        retention: RetentionPolicy::Limits,
        discard: async_nats::jetstream::stream::DiscardPolicy::New,
        max_age_zero: true,
    },
    StreamSpec {
        name: AUDIT_STREAM,
        subjects: &["valle.audit.>"],
        retention: RetentionPolicy::Limits,
        discard: async_nats::jetstream::stream::DiscardPolicy::Old,
        max_age_zero: false,
    },
];

struct RunnerSubjects {
    input_subject: String,
    consumer_name: String,
}

impl RunnerSubjects {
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

/// Owns the messaging side of actuation: the shared work streams and each
/// deployment's durable consumers.
pub struct RuntimeTopology {
    jetstream: async_nats::jetstream::Context,
    stream_max_age: Duration,
}

impl RuntimeTopology {
    pub fn new(jetstream: async_nats::jetstream::Context, stream_max_age: Duration) -> Self {
        Self {
            jetstream,
            stream_max_age,
        }
    }

    /// Connects to NATS and returns the topology, failing loudly rather than
    /// degrading: a runtime that cannot create consumers must not report a
    /// deployment as actuated.
    pub async fn connect(nats_url: &str, stream_max_age: Duration) -> anyhow::Result<Self> {
        let client = async_nats::connect(nats_url).await.map_err(|error| {
            anyhow::anyhow!("could not reach NATS at {nats_url} to create topology: {error}")
        })?;
        Ok(Self::new(
            async_nats::jetstream::new(client),
            stream_max_age,
        ))
    }

    pub async fn ensure_runner_topology(&self, plan: &SystemRunnerPlan) -> anyhow::Result<()> {
        let subjects = RunnerSubjects::from_plan(plan)?;
        let mut streams = self.ensure_streams(STREAMS).await?;
        let runs = streams
            .remove(RUNS_STREAM)
            .ok_or_else(|| anyhow::anyhow!("stream specification omitted `{RUNS_STREAM}`"))?;
        runs.create_consumer(async_nats::jetstream::consumer::pull::Config {
            durable_name: Some(subjects.consumer_name.clone()),
            filter_subject: subjects.input_subject.clone(),
            ack_policy: async_nats::jetstream::consumer::AckPolicy::Explicit,
            ack_wait: Duration::from_secs(60),
            max_deliver: 5,
            ..Default::default()
        })
        .await
        .map_err(|error| {
            anyhow::anyhow!(
                "could not create consumer `{}` on `{}`: {error}",
                subjects.consumer_name,
                subjects.input_subject
            )
        })?;
        Ok(())
    }

    pub async fn check_result_stream_retention(&self) -> anyhow::Result<()> {
        let mut stream = match self.jetstream.get_stream(COMMANDS_STREAM).await {
            Ok(stream) => stream,
            Err(error) => {
                anyhow::bail!("could not inspect stream `{COMMANDS_STREAM}`: {error}");
            }
        };

        let info = stream.info().await.map_err(|error| {
            anyhow::anyhow!("could not inspect stream info for `{COMMANDS_STREAM}`: {error}")
        })?;

        anyhow::ensure!(
            info.config.retention != RetentionPolicy::Interest,
            "result stream `{COMMANDS_STREAM}` must not use Interest retention (would drop backlogs)"
        );
        anyhow::ensure!(
            info.config.discard == async_nats::jetstream::stream::DiscardPolicy::New
                || info.config.max_age.is_zero(),
            "result stream `{COMMANDS_STREAM}` must retain unconsumed results without silent loss"
        );
        Ok(())
    }

    pub async fn check_result_consumers_ready(
        &self,
        plan: &valle_core::workflow::WorkflowPlan,
    ) -> anyhow::Result<bool> {
        let stream = match self.jetstream.get_stream(COMMANDS_STREAM).await {
            Ok(stream) => stream,
            Err(error) => {
                anyhow::bail!("could not inspect stream `{COMMANDS_STREAM}`: {error}");
            }
        };

        let mut workflow_runners = std::collections::BTreeSet::new();
        for route in &plan.routes {
            workflow_runners.insert(route.from_tram_id.as_str());
            workflow_runners.insert(route.to_tram_id.as_str());
        }

        for runner in workflow_runners {
            let consumer_name =
                valle_core::workflow::workflow_consumer_name(&plan.deployment_id, runner);
            match stream.consumer_info(&consumer_name).await {
                Ok(_) => {}
                Err(error) if consumer_info_not_found(&error) => return Ok(false),
                Err(error) => {
                    anyhow::bail!("could not inspect consumer `{consumer_name}`: {error}");
                }
            }
        }
        Ok(true)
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

        let max_age = if spec.max_age_zero {
            Duration::ZERO
        } else {
            self.stream_max_age
        };

        let create_config = async_nats::jetstream::stream::Config {
            name: spec.name.to_owned(),
            subjects: desired_subjects.clone(),
            retention: spec.retention,
            discard: spec.discard,
            max_age,
            storage: async_nats::jetstream::stream::StorageType::File,
            ..Default::default()
        };

        let mut stream = self
            .jetstream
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
            || existing.discard != spec.discard
            || existing.max_age != max_age;

        if needs_update {
            // Preserve settings we don't explicitly own.
            let mut updated = existing;
            updated.subjects = desired_subjects;
            updated.retention = spec.retention;
            updated.discard = spec.discard;
            updated.max_age = max_age;

            self.jetstream
                .update_stream(&updated)
                .await
                .map_err(|error| {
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

    /// Removes only this deployment's durable consumers. The shared streams
    /// outlive every individual deployment and are never deleted here.
    pub async fn remove_deployment_topology(
        &self,
        deployment: &DeploymentPlan,
    ) -> anyhow::Result<Vec<String>> {
        let stream = match self.jetstream.get_stream(RUNS_STREAM).await {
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

            match stream.delete_consumer(consumer).await {
                Ok(_) => consumers_removed.push(consumer.clone()),
                Err(error) if consumer_does_not_exist(&error) => {
                    // Already removed is success: undeploy remains idempotent.
                }
                Err(error) => {
                    anyhow::bail!("could not delete consumer `{consumer}`: {error}");
                }
            }
        }

        if let Ok(cmd_stream) = self.jetstream.get_stream(COMMANDS_STREAM).await {
            for runner in &deployment.runners {
                let consumer_name = valle_core::workflow::workflow_consumer_name(
                    &deployment.deployment_id.to_string(),
                    &runner.plan.tram_id,
                );
                match cmd_stream.delete_consumer(&consumer_name).await {
                    Ok(_) => consumers_removed.push(consumer_name),
                    Err(error) if consumer_does_not_exist(&error) => {}
                    Err(_) => {}
                }
            }
        }

        Ok(consumers_removed)
    }

    pub async fn consumer_drain_status(
        &self,
        deployment: &DeploymentPlan,
    ) -> anyhow::Result<DrainStatus> {
        let stream = match self.jetstream.get_stream(RUNS_STREAM).await {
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

        for runner in &deployment.runners {
            let InputTransport::Nats { consumer, .. } = &runner.plan.transport.input else {
                continue;
            };

            match stream.consumer_info(consumer).await {
                Ok(info) => {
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
                    runners.push(RunnerDrainStatus {
                        runner_id: runner.plan.tram_id.clone(),
                        num_pending: 0,
                        num_ack_pending: 0,
                        error: Some(error.to_string()),
                    });
                }
            }
        }

        Ok(DrainStatus {
            drained: drained(&runners),
            runners,
        })
    }
}

/// A deployment is drained only once every runner's consumer reports nothing
/// pending and nothing awaiting acknowledgement. A consumer that could not be
/// inspected at all is never assumed drained: that would destroy a revision
/// still holding in-flight work.
fn drained(runners: &[RunnerDrainStatus]) -> bool {
    runners.iter().all(|runner| {
        runner.error.is_none() && runner.num_pending == 0 && runner.num_ack_pending == 0
    })
}

fn stream_does_not_exist(error: &async_nats::jetstream::context::GetStreamError) -> bool {
    use async_nats::jetstream::{ErrorCode, context::GetStreamErrorKind};
    matches!(
        error.kind(),
        GetStreamErrorKind::JetStream(error)
            if error.code() == 404 || error.error_code() == ErrorCode::STREAM_NOT_FOUND
    )
}

fn consumer_does_not_exist(error: &async_nats::jetstream::stream::ConsumerError) -> bool {
    use async_nats::jetstream::{ErrorCode, stream::ConsumerErrorKind};
    matches!(
        error.kind(),
        ConsumerErrorKind::JetStream(error)
            if error.code() == 404
                || error.error_code() == ErrorCode::CONSUMER_NOT_FOUND
                || error.error_code() == ErrorCode::CONSUMER_DOES_NOT_EXIST
    )
}

fn consumer_info_not_found(error: &async_nats::jetstream::context::ConsumerInfoError) -> bool {
    use async_nats::jetstream::context::ConsumerInfoErrorKind;
    matches!(
        error.kind(),
        ConsumerInfoErrorKind::NotFound | ConsumerInfoErrorKind::StreamNotFound
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn runner(name: &str, num_pending: u64, num_ack_pending: usize) -> RunnerDrainStatus {
        RunnerDrainStatus {
            runner_id: name.into(),
            num_pending,
            num_ack_pending,
            error: None,
        }
    }

    #[test]
    fn drain_completes_only_on_zero_pending_and_zero_ack_pending() {
        assert!(drained(&[]));
        assert!(drained(&[runner("extract", 0, 0), runner("load", 0, 0)]));
        assert!(!drained(&[runner("extract", 0, 0), runner("load", 3, 0)]));
        assert!(!drained(&[runner("extract", 0, 2), runner("load", 0, 0)]));
    }

    #[test]
    fn an_uninspectable_consumer_is_never_assumed_drained() {
        let unreachable = RunnerDrainStatus {
            runner_id: "extract".into(),
            num_pending: 0,
            num_ack_pending: 0,
            error: Some("connection reset".into()),
        };
        assert!(!drained(std::slice::from_ref(&unreachable)));

        // A consumer already removed by a previous partial pass reports
        // zeros with no error, and counts as drained.
        assert!(drained(&[runner("extract", 0, 0)]));
    }
}
