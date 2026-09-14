//! NATS JetStream topology for event-driven runtime status.
//!
//! Deliberately separate from the work topology in
//! `deploy::runtime::topology`: that module creates the per-runner
//! work-queue streams and the deployment-scoped consumers that carry units
//! of work *into* a worker. Runtime status flows the other way and is
//! runtime-independent — every observer publishes the same envelope onto the
//! same stream — so it belongs to the transport/status layer instead.

use std::time::Duration;

use async_nats::jetstream::{
    consumer::{AckPolicy, pull::Config as PullConfig},
    stream::RetentionPolicy,
};
use valle_core::runtime_status::{
    RUNTIME_EVENTS_CONSUMER, RUNTIME_EVENTS_DEAD_LETTER_STREAM, RUNTIME_EVENTS_DEAD_LETTER_SUBJECT,
    RUNTIME_EVENTS_STREAM, RUNTIME_EVENTS_SUBJECT_WILDCARD,
};

#[derive(Debug, Clone)]
pub struct RuntimeEventsConfig {
    pub ack_wait: Duration,
    pub max_deliver: i64,
    pub max_age: Duration,
}

impl Default for RuntimeEventsConfig {
    fn default() -> Self {
        Self {
            ack_wait: Duration::from_secs(30),
            max_deliver: 10,
            max_age: Duration::from_secs(7 * 24 * 60 * 60),
        }
    }
}

impl RuntimeEventsConfig {
    pub fn from_environment() -> anyhow::Result<Self> {
        let mut config = Self::default();
        if let Ok(value) = std::env::var("VALLED_RUNTIME_EVENTS_MAX_AGE_SECONDS") {
            config.max_age = Duration::from_secs(value.parse()?);
        }
        if let Ok(value) = std::env::var("VALLED_RUNTIME_EVENTS_ACK_WAIT_SECONDS") {
            config.ack_wait = Duration::from_secs(value.parse()?);
        }
        if let Ok(value) = std::env::var("VALLED_RUNTIME_EVENTS_MAX_DELIVER") {
            config.max_deliver = value.parse()?;
        }
        Ok(config)
    }
}

/// Creates (or reuses) the runtime-events stream, its dead-letter stream,
/// and the durable pull consumer `valled` reads from. Must run before any
/// worker is actuated, so a worker's very first `Started` publish always has
/// somewhere durable to land.
pub async fn ensure_runtime_events_topology(
    jetstream: &async_nats::jetstream::Context,
    config: &RuntimeEventsConfig,
) -> anyhow::Result<async_nats::jetstream::consumer::PullConsumer> {
    let stream = jetstream
        .get_or_create_stream(async_nats::jetstream::stream::Config {
            name: RUNTIME_EVENTS_STREAM.to_owned(),
            subjects: vec![RUNTIME_EVENTS_SUBJECT_WILDCARD.to_owned()],
            retention: RetentionPolicy::Limits,
            max_age: config.max_age,
            ..Default::default()
        })
        .await
        .map_err(|error| {
            anyhow::anyhow!("could not create stream `{RUNTIME_EVENTS_STREAM}`: {error}")
        })?;

    jetstream
        .get_or_create_stream(async_nats::jetstream::stream::Config {
            name: RUNTIME_EVENTS_DEAD_LETTER_STREAM.to_owned(),
            subjects: vec![RUNTIME_EVENTS_DEAD_LETTER_SUBJECT.to_owned()],
            retention: RetentionPolicy::Limits,
            max_age: config.max_age,
            ..Default::default()
        })
        .await
        .map_err(|error| {
            anyhow::anyhow!(
                "could not create stream `{RUNTIME_EVENTS_DEAD_LETTER_STREAM}`: {error}"
            )
        })?;
    let consumer = stream
        .create_consumer(PullConfig {
            durable_name: Some(RUNTIME_EVENTS_CONSUMER.to_owned()),
            filter_subject: RUNTIME_EVENTS_SUBJECT_WILDCARD.to_owned(),
            ack_policy: AckPolicy::Explicit,
            ack_wait: config.ack_wait,
            max_deliver: config.max_deliver,
            ..Default::default()
        })
        .await
        .map_err(|error| {
            anyhow::anyhow!("could not create consumer `{RUNTIME_EVENTS_CONSUMER}`: {error}")
        })?;

    Ok(consumer)
}
