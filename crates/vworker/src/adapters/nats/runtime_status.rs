//! Publishes [`RuntimeEventEnvelope`] lifecycle/heartbeat facts to the
//! dedicated runtime-events NATS stream `valled` consumes.
//!
//! Deliberately separate from [`super::snooper::SnoopAuditAdapter`]: audit
//! and operational runtime status have different retention, failure,
//! authorization, and evolution requirements, so this publisher is never
//! subject to a plan's `audit.failure_policy`. A plan configured with
//! best-effort audit must not silently make runtime health best-effort too —
//! every call here always propagates a publication failure.

use std::{
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use valle_core::{
    objects::ContentDigest,
    runtime_status::{
        RUNTIME_EVENT_SCHEMA_VERSION, RuntimeEventEnvelope, RuntimeEventKind,
        RuntimeInstanceIdentity,
    },
};

/// Bounded in-memory retry/backoff so transient NATS unavailability does not
/// immediately kill an otherwise-healthy worker. Once exhausted, the caller
/// gets a clear, fatal error instead of status being silently dropped.
const MAX_PUBLISH_ATTEMPTS: u32 = 5;
const INITIAL_RETRY_DELAY: Duration = Duration::from_millis(200);
const MAX_RETRY_DELAY: Duration = Duration::from_secs(5);

/// Everything a worker knows about itself at assembly time, pinned for its
/// whole process life. Kept separate from [`RuntimeStatusPublisher`] so
/// envelope construction can be unit-tested without a NATS connection.
#[derive(Debug, Clone)]
pub struct RuntimeStatusIdentity {
    pub deployment_id: String,
    pub world_id: String,
    pub runner_id: String,
    pub plan_digest: ContentDigest,
    pub runtime_kind: String,
    pub instance: RuntimeInstanceIdentity,
}

impl RuntimeStatusIdentity {
    fn build_envelope(
        &self,
        sequence: u64,
        occurred_unix_ms: u64,
        event: RuntimeEventKind,
    ) -> RuntimeEventEnvelope {
        RuntimeEventEnvelope {
            schema_version: RUNTIME_EVENT_SCHEMA_VERSION,
            event_id: format!("{}:runtime:{sequence}", self.instance.instance_id),
            sequence,
            occurred_unix_ms,
            deployment_id: self.deployment_id.clone(),
            world_id: self.world_id.clone(),
            runner_id: self.runner_id.clone(),
            plan_digest: self.plan_digest.clone(),
            runtime_kind: self.runtime_kind.clone(),
            instance: self.instance.clone(),
            event,
        }
    }
}

pub struct RuntimeStatusPublisher {
    jetstream: async_nats::jetstream::Context,
    identity: RuntimeStatusIdentity,
    sequence: AtomicU64,
}

impl RuntimeStatusPublisher {
    pub fn new(jetstream: async_nats::jetstream::Context, identity: RuntimeStatusIdentity) -> Self {
        Self {
            jetstream,
            identity,
            sequence: AtomicU64::new(0),
        }
    }

    pub async fn publish(&self, event: RuntimeEventKind) -> anyhow::Result<()> {
        let sequence = self.sequence.fetch_add(1, Ordering::SeqCst) + 1;
        let envelope = self
            .identity
            .build_envelope(sequence, unix_millis()?, event);
        envelope.validate()?;
        publish_with_retry(&self.jetstream, &envelope).await
    }
}

async fn publish_with_retry(
    jetstream: &async_nats::jetstream::Context,
    envelope: &RuntimeEventEnvelope,
) -> anyhow::Result<()> {
    let subject = envelope.subject();
    let payload = serde_json::to_vec(envelope)?;
    let mut headers = async_nats::HeaderMap::new();
    headers.insert("Nats-Msg-Id", envelope.event_id.as_str());

    let mut delay = INITIAL_RETRY_DELAY;
    let mut last_error = None;
    for attempt in 1..=MAX_PUBLISH_ATTEMPTS {
        let outcome = async {
            jetstream
                .publish_with_headers(subject.clone(), headers.clone(), payload.clone().into())
                .await
                .map_err(|error| anyhow::anyhow!(error.to_string()))?
                .await
                .map_err(|error| anyhow::anyhow!(error.to_string()))
        }
        .await;
        match outcome {
            Ok(_) => return Ok(()),
            Err(error) => {
                tracing::warn!(
                    attempt,
                    event_id = %envelope.event_id,
                    %error,
                    "runtime status publication attempt failed"
                );
                last_error = Some(error);
                if attempt < MAX_PUBLISH_ATTEMPTS {
                    tokio::time::sleep(delay).await;
                    delay = (delay * 2).min(MAX_RETRY_DELAY);
                }
            }
        }
    }
    Err(anyhow::anyhow!(
        "runtime status publication exhausted {MAX_PUBLISH_ATTEMPTS} attempts for event `{}`: {}",
        envelope.event_id,
        last_error
            .map(|error| error.to_string())
            .unwrap_or_default()
    ))
}

fn unix_millis() -> anyhow::Result<u64> {
    Ok(SystemTime::now()
        .duration_since(UNIX_EPOCH)?
        .as_millis()
        .try_into()?)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn identity() -> RuntimeStatusIdentity {
        RuntimeStatusIdentity {
            deployment_id: "dep-1".into(),
            world_id: "demo".into(),
            runner_id: "extract".into(),
            plan_digest: ContentDigest::blake3("a".repeat(64)).unwrap(),
            runtime_kind: "docker".into(),
            instance: RuntimeInstanceIdentity {
                instance_id: "instance-1".into(),
                instance_name: "valle-demo-extract-0".into(),
                replica: Some(0),
            },
        }
    }

    #[test]
    fn envelope_sequence_and_event_id_are_deterministic() {
        let envelope = identity().build_envelope(1, 1_700_000_000_000, RuntimeEventKind::Started);
        assert_eq!(envelope.event_id, "instance-1:runtime:1");
        assert_eq!(envelope.sequence, 1);
        assert_eq!(envelope.subject(), "valle.runtime.events.dep-1.extract");
        envelope.validate().unwrap();
    }

    #[test]
    fn sequence_increments_produce_distinct_deterministic_event_ids() {
        let identity = identity();
        let first = identity.build_envelope(1, 1, RuntimeEventKind::Started);
        let second = identity.build_envelope(2, 2, RuntimeEventKind::Ready);
        assert_eq!(first.sequence, 1);
        assert_eq!(second.sequence, 2);
        assert_eq!(first.event_id, "instance-1:runtime:1");
        assert_eq!(second.event_id, "instance-1:runtime:2");
        assert_ne!(first.event_id, second.event_id);
    }

    #[test]
    fn built_envelope_carries_the_pinned_identity() {
        let envelope = identity().build_envelope(
            1,
            1,
            RuntimeEventKind::Failed {
                reason: "oom".into(),
                retryable: true,
            },
        );
        assert_eq!(envelope.deployment_id, "dep-1");
        assert_eq!(envelope.world_id, "demo");
        assert_eq!(envelope.runner_id, "extract");
        assert_eq!(envelope.runtime_kind, "docker");
        assert_eq!(envelope.instance.instance_id, "instance-1");
        envelope.validate().unwrap();
    }

    #[test]
    fn envelope_publishes_only_to_its_exact_expected_subject() {
        let mut identity = identity();
        identity.deployment_id = "dep-2".into();
        identity.runner_id = "candidate".into();
        let envelope = identity.build_envelope(1, 1, RuntimeEventKind::Heartbeat);
        assert_eq!(envelope.subject(), "valle.runtime.events.dep-2.candidate");
    }
}
