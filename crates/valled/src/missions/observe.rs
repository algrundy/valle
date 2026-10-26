//! Observes job outcomes on JetStream and hands them to the coordinator.
//!
//! Three durable pull consumers read streams the workers already publish to:
//! result envelopes (`VALLE_COMMANDS`), dead letters (`VALLE_RUN_DLQ`), and
//! worker audit events (`VALLE_AUDIT_V3`, for "a worker started the job").
//! They start at new messages when first created and resume where they left
//! off after a restart, so an outcome published while Valled was down is
//! applied when it returns. A message is acknowledged only after the
//! coordinator applied it; messages about jobs that are not missions are
//! acknowledged and ignored.

use std::{sync::Arc, time::Duration};

use async_nats::jetstream::consumer::{AckPolicy, DeliverPolicy, PullConsumer, pull::Config};
use futures_util::StreamExt;
use valle_core::{
    audit::{AuditEvent, AuditEventKind},
    transport::ResultEnvelope,
};

use super::coordinator::{JobOutcome, MissionCoordinator};
use crate::deploy::runtime::topology::{AUDIT_STREAM, COMMANDS_STREAM, DEAD_LETTER_STREAM};

const RETRY_DELAY: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, Copy)]
enum Feed {
    Results,
    DeadLetters,
    Audit,
}

impl Feed {
    fn stream(self) -> &'static str {
        match self {
            Self::Results => COMMANDS_STREAM,
            Self::DeadLetters => DEAD_LETTER_STREAM,
            Self::Audit => AUDIT_STREAM,
        }
    }

    fn durable(self) -> &'static str {
        match self {
            Self::Results => "valled-missions-results",
            Self::DeadLetters => "valled-missions-dead-letters",
            Self::Audit => "valled-missions-audit",
        }
    }

    fn filter(self) -> &'static str {
        match self {
            Self::Results => "valle.deployments.*.runners.*.commands",
            Self::DeadLetters => "valle.deployments.*.runners.*.runs.dead",
            Self::Audit => "valle.audit.>",
        }
    }

    fn outcome(self, payload: &[u8]) -> Option<JobOutcome> {
        match self {
            Self::Results => {
                let envelope: ResultEnvelope = serde_json::from_slice(payload).ok()?;
                Some(JobOutcome::Succeeded {
                    job_id: envelope.job_id,
                    outputs: envelope.outputs,
                })
            }
            Self::DeadLetters => dead_letter(payload),
            Self::Audit => {
                let event: AuditEvent = serde_json::from_slice(payload).ok()?;
                match event.kind {
                    AuditEventKind::ComponentStarted { .. } => Some(JobOutcome::Started {
                        job_id: event.job_id?,
                    }),
                    _ => None,
                }
            }
        }
    }
}

/// Vworker's dead-letter record carries the rejected work envelope's bytes.
/// Only the job id is read from them: an envelope may have been rejected
/// precisely because the rest of it was invalid.
fn dead_letter(payload: &[u8]) -> Option<JobOutcome> {
    #[derive(serde::Deserialize)]
    struct DeadLetter {
        reason: String,
        payload: Vec<u8>,
    }
    let record: DeadLetter = serde_json::from_slice(payload).ok()?;
    let envelope: serde_json::Value = serde_json::from_slice(&record.payload).ok()?;
    Some(JobOutcome::DeadLettered {
        job_id: envelope.get("job")?.get("id")?.as_str()?.to_owned(),
        reason: record.reason,
    })
}

pub struct OutcomeObserver {
    jetstream: async_nats::jetstream::Context,
    coordinator: Arc<MissionCoordinator>,
}

impl OutcomeObserver {
    pub fn new(
        jetstream: async_nats::jetstream::Context,
        coordinator: Arc<MissionCoordinator>,
    ) -> Self {
        Self {
            jetstream,
            coordinator,
        }
    }

    pub async fn run(&self, shutdown: tokio::sync::watch::Receiver<bool>) -> anyhow::Result<()> {
        tokio::try_join!(
            self.follow(Feed::Results, shutdown.clone()),
            self.follow(Feed::DeadLetters, shutdown.clone()),
            self.follow(Feed::Audit, shutdown),
        )?;
        Ok(())
    }

    /// Follows one feed until shutdown, reconnecting after any interruption.
    /// The streams are created when the first deployment is actuated, so
    /// waiting for them is normal on a fresh installation.
    async fn follow(
        &self,
        feed: Feed,
        mut shutdown: tokio::sync::watch::Receiver<bool>,
    ) -> anyhow::Result<()> {
        loop {
            let consumer = match self.consumer(feed).await {
                Ok(consumer) => Some(consumer),
                Err(error) => {
                    tracing::debug!(?feed, %error, "mission outcome feed not ready");
                    None
                }
            };
            if let Some(consumer) = consumer {
                match self.drain(feed, &consumer, &mut shutdown).await {
                    Ok(true) => return Ok(()),
                    Ok(false) => {}
                    Err(error) => tracing::warn!(?feed, %error, "mission outcome feed interrupted"),
                }
            }
            tokio::select! {
                _ = tokio::time::sleep(RETRY_DELAY) => {}
                changed = shutdown.changed() => {
                    if changed.is_err() || *shutdown.borrow() { return Ok(()); }
                }
            }
        }
    }

    async fn consumer(&self, feed: Feed) -> anyhow::Result<PullConsumer> {
        let stream = self
            .jetstream
            .get_stream(feed.stream())
            .await
            .map_err(|error| anyhow::anyhow!("stream `{}`: {error}", feed.stream()))?;
        stream
            .get_or_create_consumer(
                feed.durable(),
                Config {
                    durable_name: Some(feed.durable().to_owned()),
                    filter_subject: feed.filter().to_owned(),
                    deliver_policy: DeliverPolicy::New,
                    ack_policy: AckPolicy::Explicit,
                    ack_wait: Duration::from_secs(30),
                    ..Default::default()
                },
            )
            .await
            .map_err(|error| anyhow::anyhow!("consumer `{}`: {error}", feed.durable()))
    }

    /// Returns `Ok(true)` on shutdown.
    async fn drain(
        &self,
        feed: Feed,
        consumer: &PullConsumer,
        shutdown: &mut tokio::sync::watch::Receiver<bool>,
    ) -> anyhow::Result<bool> {
        let mut messages = consumer.messages().await?;
        loop {
            tokio::select! {
                message = messages.next() => {
                    let Some(message) = message else { return Ok(false); };
                    let message = message.map_err(|error| anyhow::anyhow!(error.to_string()))?;
                    let applied = match feed.outcome(&message.payload) {
                        Some(outcome) => self.coordinator.apply(&outcome).await,
                        None => Ok(()),
                    };
                    match applied {
                        Ok(()) => message
                            .ack()
                            .await
                            .map_err(|error| anyhow::anyhow!(error.to_string()))?,
                        Err(error) => {
                            tracing::warn!(?feed, error = ?error, "mission outcome not applied; retrying");
                            message
                                .ack_with(async_nats::jetstream::AckKind::Nak(Some(RETRY_DELAY)))
                                .await
                                .map_err(|error| anyhow::anyhow!(error.to_string()))?;
                        }
                    }
                }
                changed = shutdown.changed() => {
                    if changed.is_err() || *shutdown.borrow() { return Ok(true); }
                }
            }
        }
    }
}

/// Writes job cancellations into the bucket Vworkers watch.
pub struct KvStopSignals {
    jetstream: async_nats::jetstream::Context,
    store: tokio::sync::OnceCell<async_nats::jetstream::kv::Store>,
}

impl KvStopSignals {
    pub fn new(jetstream: async_nats::jetstream::Context) -> Self {
        Self {
            jetstream,
            store: tokio::sync::OnceCell::new(),
        }
    }

    async fn store(&self) -> anyhow::Result<&async_nats::jetstream::kv::Store> {
        use valle_core::cancellation::{
            JOB_CANCELLATION_BUCKET, JOB_CANCELLATION_RETENTION_SECONDS,
        };
        self.store
            .get_or_try_init(|| async {
                if let Ok(store) = self.jetstream.get_key_value(JOB_CANCELLATION_BUCKET).await {
                    return Ok(store);
                }
                self.jetstream
                    .create_key_value(async_nats::jetstream::kv::Config {
                        bucket: JOB_CANCELLATION_BUCKET.into(),
                        description: "Valle job cancellations".into(),
                        history: 1,
                        max_age: Duration::from_secs(JOB_CANCELLATION_RETENTION_SECONDS),
                        ..Default::default()
                    })
                    .await
                    .map_err(|error| anyhow::anyhow!("job cancellation bucket: {error}"))
            })
            .await
    }
}

#[async_trait::async_trait]
impl super::coordinator::StopSignals for KvStopSignals {
    async fn signal(
        &self,
        cancellation: &valle_core::cancellation::JobCancellation,
    ) -> anyhow::Result<()> {
        self.store()
            .await?
            .put(
                valle_core::cancellation::cancellation_key(&cancellation.job_id),
                serde_json::to_vec(cancellation)?.into(),
            )
            .await
            .map_err(|error| anyhow::anyhow!("could not record job cancellation: {error}"))?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_worker_dead_letter_names_the_rejected_job() {
        let envelope = serde_json::json!({
            "schema_version": 1, "system_id": "w", "tram_id": "t",
            "job": {"id": "job-1"}
        });
        let record = serde_json::json!({
            "schema_version": 1,
            "reason": "job cancelled: requested by an operator",
            "source_subject": "valle.deployments.x.runners.y.runs",
            "payload": serde_json::to_vec(&envelope).unwrap(),
        });
        assert_eq!(
            dead_letter(&serde_json::to_vec(&record).unwrap()),
            Some(JobOutcome::DeadLettered {
                job_id: "job-1".into(),
                reason: "job cancelled: requested by an operator".into(),
            })
        );
        assert!(dead_letter(b"not json").is_none());
    }
}
