use async_trait::async_trait;
use serde::{Deserialize, Serialize};

use crate::{
    components::ContractId,
    objects::{ContentDigest, validate_token},
};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuditPlan {
    pub sink: AuditSinkPlan,
    pub failure_policy: AuditFailurePolicy,
}
impl AuditPlan {
    pub fn validate(&self) -> anyhow::Result<()> {
        match &self.sink {
            AuditSinkPlan::Snoop { subject } => validate_token("audit subject", subject),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AuditSinkPlan {
    Snoop { subject: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuditFailurePolicy {
    FailClosed,
    Buffer,
    BestEffort,
    Required,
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
    WorkerHeartbeat,
    WorkerStopped,
    JobReceived {
        attempt: u32,
    },
    AuthorizationGranted {
        component_id: Option<String>,
    },
    AuthorizationDenied {
        component_id: Option<String>,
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
        component_id: String,
        digest: ContentDigest,
    },
    ComponentCompiled {
        component_id: String,
        digest: ContentDigest,
    },
    ComponentStarted {
        component_id: String,
    },
    ComponentCompleted {
        component_id: String,
        outputs: Vec<AuditOutput>,
    },
    ComponentFailed {
        component_id: String,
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
    async fn record(&self, event: &AuditEvent) -> anyhow::Result<()>;
}
