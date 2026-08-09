//! Copy into `core/src/audit.rs`, then export it with `pub mod audit;`.

use async_trait::async_trait;
use serde::{Deserialize, Serialize};

use crate::{components::ContractId, objects::ContentDigest};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuditPlan {
    pub sink: AuditSinkPlan,
    pub failure_policy: AuditFailurePolicy,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AuditSinkPlan {
    Snoop { subject: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuditFailurePolicy {
    /// The operation does not continue until the sink confirms acceptance.
    /// A NATS implementation confirms acceptance with a JetStream publish ACK.
    Required,
    /// Delivery is attempted, but an unavailable sink does not stop work.
    BestEffort,
}

impl AuditPlan {
    pub fn validate(&self) -> anyhow::Result<()> {
        match &self.sink {
            AuditSinkPlan::Snoop { subject } => validate_subject(subject),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkerIdentity {
    pub subsystem_id: String,
    pub deployment_id: String,
    pub instance_id: String,
    pub plan_digest: ContentDigest,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuditEvent {
    pub schema_version: u32,
    pub event_id: String,
    pub occurred_unix_ms: u64,
    pub worker: WorkerIdentity,
    pub execution_id: Option<String>,
    pub trace_id: Option<String>,
    pub job_id: Option<String>,
    pub kind: AuditEventKind,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum AuditEventKind {
    WorkerStarted,
    WorkerStopped,
    JobReceived {
        attempt: u32,
    },
    AuthorizationGranted {
        stage_id: Option<String>,
    },
    AuthorizationDenied {
        stage_id: Option<String>,
        reason: String,
    },
    ObjectAccessed {
        operation: ObjectOperation,
        store_id: String,
        bucket: String,
        object_key: String,
        digest: ContentDigest,
    },
    ComponentCacheHit {
        stage_id: String,
        digest: ContentDigest,
    },
    ComponentCompiled {
        stage_id: String,
        digest: ContentDigest,
    },
    ComponentStarted {
        stage_id: String,
    },
    ComponentCompleted {
        stage_id: String,
        outputs: Vec<AuditOutput>,
    },
    ComponentFailed {
        stage_id: String,
        code: String,
        retryable: bool,
    },
    ResultPublished {
        outputs: Vec<AuditOutput>,
    },
    JobFinished {
        disposition: JobDisposition,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ObjectOperation {
    Read,
    Write,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuditOutput {
    pub contract: ContractId,
    pub size_bytes: u64,
    pub emitted_records: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobDisposition {
    Acknowledged,
    Retry,
    DeadLetter,
}

#[async_trait]
pub trait AuditSink: Send + Sync {
    /// Returns only after the configured transport accepts the event. A NATS
    /// implementation should return after the JetStream publish ACK. Retry and
    /// best-effort behavior are worker policy, not sink behavior.
    async fn record(&self, event: &AuditEvent) -> anyhow::Result<()>;
}

fn validate_subject(subject: &str) -> anyhow::Result<()> {
    anyhow::ensure!(!subject.is_empty(), "audit subject is empty");
    anyhow::ensure!(
        subject.split('.').all(|segment| {
            !segment.is_empty()
                && segment
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
        }),
        "audit subject must be exact and cannot contain wildcards"
    );
    Ok(())
}
