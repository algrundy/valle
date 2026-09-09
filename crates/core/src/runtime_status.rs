//! Versioned runtime-status contract published by workers (and, later, a
//! Kubernetes observer) and consumed by `valled`'s durable NATS JetStream
//! consumer.
//!
//! This is deliberately separate from [`crate::audit`]: audit and
//! operational runtime status have different retention, failure,
//! authorization, and evolution requirements, so they get their own stream
//! and their own envelope even though the shapes rhyme.

use serde::{Deserialize, Serialize};

use crate::objects::{ContentDigest, validate_token};

/// Only schema version currently understood by `valled`'s consumer.
pub const RUNTIME_EVENT_SCHEMA_VERSION: u32 = 1;

/// Dedicated runtime-status stream. Kept separate from the audit stream
/// (`VALLE_AUDIT_V3`) and the per-tram work streams (`VALLE_RUNS`) because it
/// has its own retention and consumer semantics.
pub const RUNTIME_EVENTS_STREAM: &str = "VALLE_RUNTIME_EVENTS_V1";

/// Subject wildcard covering every runtime event, for stream binding.
pub const RUNTIME_EVENTS_SUBJECT_WILDCARD: &str = "valle.runtime.events.*.*";

/// Durable pull consumer name `valled` uses against [`RUNTIME_EVENTS_STREAM`].
pub const RUNTIME_EVENTS_CONSUMER: &str = "valled-runtime-status-v1";

/// Dedicated dead-letter stream for malformed or permanently invalid runtime
/// events. Kept separate from [`RUNTIME_EVENTS_STREAM`] so a poison message
/// cannot occupy a slot in the live status stream.
pub const RUNTIME_EVENTS_DEAD_LETTER_STREAM: &str = "VALLE_RUNTIME_EVENTS_DLQ_V1";

/// Subject dead-lettered runtime events are published to.
pub const RUNTIME_EVENTS_DEAD_LETTER_SUBJECT: &str = "valle.runtime.dead";

/// Builds the normal runtime-event subject for one deployment/runner pair:
/// `valle.runtime.events.<deployment-id>.<runner-id>`.
///
/// The payload remains authoritative; this only produces routing
/// information, and callers must confirm it matches the envelope.
pub fn runtime_event_subject(deployment_id: &str, runner_id: &str) -> String {
    format!("valle.runtime.events.{deployment_id}.{runner_id}")
}

/// One lifecycle or heartbeat fact about a single runtime instance.
///
/// `sequence` is monotonically increasing per runtime instance and is the
/// only ordering authority: NATS redelivery and out-of-order arrival must
/// never be trusted to reflect true event order, so a consumer must compare
/// `sequence` against what it has already recorded rather than trusting
/// arrival order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuntimeEventEnvelope {
    pub schema_version: u32,
    pub event_id: String,
    pub sequence: u64,
    pub occurred_unix_ms: u64,

    pub deployment_id: String,
    pub world_id: String,
    pub runner_id: String,
    pub plan_digest: ContentDigest,

    pub runtime_kind: String,
    pub instance: RuntimeInstanceIdentity,
    pub event: RuntimeEventKind,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuntimeInstanceIdentity {
    pub instance_id: String,
    pub instance_name: String,

    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replica: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RuntimeEventKind {
    Started,
    Ready,
    Heartbeat,
    Stopping,
    Stopped,
    Failed { reason: String, retryable: bool },
}

impl RuntimeEventEnvelope {
    /// The subject this envelope must be published to. Subject fields are
    /// routing information derived from the payload, never a second source
    /// of truth.
    pub fn subject(&self) -> String {
        runtime_event_subject(&self.deployment_id, &self.runner_id)
    }

    pub fn validate(&self) -> anyhow::Result<()> {
        anyhow::ensure!(
            self.schema_version == RUNTIME_EVENT_SCHEMA_VERSION,
            "unsupported runtime event schema version {}",
            self.schema_version
        );
        anyhow::ensure!(
            !self.event_id.trim().is_empty(),
            "runtime event id is empty"
        );
        anyhow::ensure!(self.sequence > 0, "runtime event sequence must be positive");
        anyhow::ensure!(
            self.occurred_unix_ms > 0,
            "runtime event timestamp is invalid"
        );
        validate_subject_token("deployment id", &self.deployment_id)?;
        validate_subject_token("runner id", &self.runner_id)?;
        validate_token("world id", &self.world_id)?;
        validate_token("runtime kind", &self.runtime_kind)?;
        self.instance.validate()?;
        if let RuntimeEventKind::Failed { reason, .. } = &self.event {
            anyhow::ensure!(!reason.trim().is_empty(), "failure reason is empty");
        }
        Ok(())
    }
}

impl RuntimeInstanceIdentity {
    pub fn validate(&self) -> anyhow::Result<()> {
        validate_token("instance id", &self.instance_id)?;
        anyhow::ensure!(
            !self.instance_name.trim().is_empty(),
            "instance name is empty"
        );
        Ok(())
    }
}

/// Stricter than [`validate_token`]: rejects `.` (the NATS subject token
/// separator) so a hostile or malformed id cannot smuggle extra subject
/// tokens into `valle.runtime.events.<deployment-id>.<runner-id>`.
fn validate_subject_token(label: &str, value: &str) -> anyhow::Result<()> {
    anyhow::ensure!(!value.is_empty(), "{label} is empty");
    anyhow::ensure!(
        value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b':')),
        "{label} is not a valid NATS subject token"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn envelope(event: RuntimeEventKind) -> RuntimeEventEnvelope {
        RuntimeEventEnvelope {
            schema_version: RUNTIME_EVENT_SCHEMA_VERSION,
            event_id: "instance-1:runtime:1".into(),
            sequence: 1,
            occurred_unix_ms: 1_700_000_000_000,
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
            event,
        }
    }

    #[test]
    fn valid_envelope_passes_validation() {
        envelope(RuntimeEventKind::Started).validate().unwrap();
        envelope(RuntimeEventKind::Ready).validate().unwrap();
        envelope(RuntimeEventKind::Heartbeat).validate().unwrap();
        envelope(RuntimeEventKind::Stopping).validate().unwrap();
        envelope(RuntimeEventKind::Stopped).validate().unwrap();
        envelope(RuntimeEventKind::Failed {
            reason: "oom".into(),
            retryable: true,
        })
        .validate()
        .unwrap();
    }

    #[test]
    fn rejects_unsupported_schema_version() {
        let mut event = envelope(RuntimeEventKind::Started);
        event.schema_version = 0;
        assert!(event.validate().is_err());
        event.schema_version = 2;
        assert!(event.validate().is_err());
    }

    #[test]
    fn rejects_empty_event_id() {
        let mut event = envelope(RuntimeEventKind::Started);
        event.event_id = String::new();
        assert!(event.validate().is_err());
    }

    #[test]
    fn rejects_zero_sequence() {
        let mut event = envelope(RuntimeEventKind::Started);
        event.sequence = 0;
        assert!(event.validate().is_err());
    }

    #[test]
    fn rejects_zero_timestamp() {
        let mut event = envelope(RuntimeEventKind::Started);
        event.occurred_unix_ms = 0;
        assert!(event.validate().is_err());
    }

    #[test]
    fn rejects_empty_identifiers() {
        for mutate in [
            |event: &mut RuntimeEventEnvelope| event.deployment_id.clear(),
            |event: &mut RuntimeEventEnvelope| event.world_id.clear(),
            |event: &mut RuntimeEventEnvelope| event.runner_id.clear(),
            |event: &mut RuntimeEventEnvelope| event.runtime_kind.clear(),
            |event: &mut RuntimeEventEnvelope| event.instance.instance_id.clear(),
            |event: &mut RuntimeEventEnvelope| event.instance.instance_name.clear(),
        ] {
            let mut event = envelope(RuntimeEventKind::Started);
            mutate(&mut event);
            assert!(event.validate().is_err());
        }
    }

    #[test]
    fn rejects_subject_unsafe_identifiers() {
        let mut event = envelope(RuntimeEventKind::Started);
        event.deployment_id = "dep.1".into();
        assert!(event.validate().is_err());

        let mut event = envelope(RuntimeEventKind::Started);
        event.runner_id = "extract.two".into();
        assert!(event.validate().is_err());
    }

    #[test]
    fn rejects_empty_failure_reason() {
        let mut event = envelope(RuntimeEventKind::Failed {
            reason: String::new(),
            retryable: false,
        });
        assert!(event.validate().is_err());
        if let RuntimeEventKind::Failed { reason, .. } = &mut event.event {
            *reason = "   ".into();
        }
        assert!(event.validate().is_err());
    }

    #[test]
    fn subject_matches_deployment_and_runner() {
        let event = envelope(RuntimeEventKind::Started);
        assert_eq!(event.subject(), "valle.runtime.events.dep-1.extract");
    }

    #[test]
    fn envelope_json_shape_is_stable() {
        let event = envelope(RuntimeEventKind::Heartbeat);
        let value = serde_json::to_value(&event).unwrap();
        assert_eq!(
            value,
            serde_json::json!({
                "schema_version": 1,
                "event_id": "instance-1:runtime:1",
                "sequence": 1,
                "occurred_unix_ms": 1_700_000_000_000_u64,
                "deployment_id": "dep-1",
                "world_id": "demo",
                "runner_id": "extract",
                "plan_digest": {
                    "algorithm": "blake3",
                    "hex": "a".repeat(64),
                },
                "runtime_kind": "docker",
                "instance": {
                    "instance_id": "instance-1",
                    "instance_name": "valle-demo-extract-0",
                    "replica": 0,
                },
                "event": { "kind": "heartbeat" },
            })
        );
    }

    #[test]
    fn failed_event_json_shape_includes_reason_and_retryable() {
        let event = envelope(RuntimeEventKind::Failed {
            reason: "oom-killed".into(),
            retryable: true,
        });
        let value = serde_json::to_value(&event).unwrap();
        assert_eq!(
            value["event"],
            serde_json::json!({
                "kind": "failed",
                "reason": "oom-killed",
                "retryable": true,
            })
        );
    }

    #[test]
    fn round_trips_through_json() {
        let event = envelope(RuntimeEventKind::Ready);
        let bytes = serde_json::to_vec(&event).unwrap();
        let parsed: RuntimeEventEnvelope = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(event, parsed);
    }
}
