use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;
pub use valle_core::workflow::RoutedAdmission;
use valle_core::{context::ExecutionContext, jobs::TypedObjectRef, transport::WorkEnvelope};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DispatchJob {
    /// Internal database/outbox identity. The worker sees `envelope.job.id`.
    pub dispatch_id: Uuid,
    pub subject: String,
    pub envelope: WorkEnvelope,
    pub created_at: DateTime<Utc>,
}

/// The caller names a system bound by a world. It never supplies query,
/// access, capability, or resource authority; valled resolves those from the
/// active immutable system runner plan.
#[derive(Debug, Clone)]
pub struct ScheduleRequest {
    pub execution: ExecutionContext,
    pub world_id: String,
    pub system_id: String,
    pub inputs: Vec<TypedObjectRef>,
    pub idempotency_key: String,
    /// For a transform-service binding: which transform id to run. Only an
    /// id — Valled resolves it inside the binding's authorized namespace and
    /// pins the active revision's exact digest. Never a definition or SQL.
    pub transform_id: Option<String>,
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct OutboxMessage {
    #[sqlx(try_from = "String")]
    pub source: OutboxSource,
    pub id: Uuid,
    pub subject: String,
    pub payload: serde_json::Value,
    pub attempts: i32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutboxSource {
    Dispatch,
    Control,
}

impl TryFrom<String> for OutboxSource {
    type Error = String;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        match value.as_str() {
            "dispatch" => Ok(Self::Dispatch),
            "control" => Ok(Self::Control),
            _ => Err(format!("unknown outbox source `{value}`")),
        }
    }
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct ValangSubmission {
    pub id: Uuid,
    pub source: String,
    pub source_digest: String,
    pub profile: String,
    pub author_plane: String,
    pub tenant_id: Option<String>,
    pub submitted_by: String,
}

/// One new inbox row. The digest is BLAKE3 over the exact UTF-8 source bytes;
/// the daemon re-verifies it before compiling.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewSubmission {
    pub id: Uuid,
    pub source: String,
    pub source_digest: String,
    pub profile: String,
    pub author_plane: String,
    pub tenant_id: Option<String>,
    pub submitted_by: String,
    pub idempotency_key: String,
}

/// Whether a submit call inserted a new row or replayed an existing one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SubmissionOutcome {
    Created,
    Replayed,
}

/// The stable result of a submit call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubmissionReceipt {
    pub submission_id: Uuid,
    pub status: String,
    pub source_digest: String,
    pub outcome: SubmissionOutcome,
}

/// The saved composition revision a composer submission was made from.
/// `content_digest` identifies the authored drawing (layout excluded);
/// `composition_digest` identifies what it resolved to and was submitted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompositionSource {
    pub space_id: String,
    pub composition_id: String,
    pub revision: i64,
    pub content_digest: String,
    pub composition_digest: String,
    pub world_id: String,
    pub catalog_digest: String,
}

/// Stable JSON observation of one submission: its lifecycle, diagnostics, and
/// the deployments/runners the daemon planned from its manifest. Field names
/// and order are the `valled status` contract.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SubmissionStatus {
    pub submission_id: Uuid,
    pub status: String,
    pub profile: String,
    pub author_plane: String,
    pub tenant_id: Option<String>,
    pub submitted_by: String,
    pub source_digest: String,
    pub manifest_digest: Option<String>,
    pub diagnostics: Option<serde_json::Value>,
    pub created_at: DateTime<Utc>,
    pub claimed_at: Option<DateTime<Utc>>,
    pub completed_at: Option<DateTime<Utc>>,
    pub deployments: Vec<SubmissionDeploymentStatus>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SubmissionDeploymentStatus {
    pub deployment_id: Uuid,
    pub system_id: String,
    pub revision: i64,
    pub rollback_of: Option<Uuid>,
    pub status: String,
    pub created_at: DateTime<Utc>,
    pub runners: Vec<SubmissionRunnerStatus>,
}

/// A running deployment visible to a space, with its activation state.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RunningDeploymentStatus {
    pub deployment: SubmissionDeploymentStatus,
    pub activation_state: String,
    pub source_digest: String,
    /// Present when the deployment came from a saved composer revision.
    pub composition: Option<CompositionSource>,
    pub routes: Vec<(String, valle_core::plans::OutboundRoute)>,
    pub admitted_jobs: i64,
    pub last_admitted_at: Option<DateTime<Utc>>,
}

/// How long a candidate may stay a candidate before it is treated as an
/// abandoned activation. Activation waits for runner rollout (minutes at
/// most); a candidate older than this is no longer being started by anyone.
pub const STALLED_CANDIDATE_AFTER: chrono::TimeDelta = chrono::TimeDelta::minutes(15);

/// Whether an operator may retire a deployment in this state: an active or
/// draining one, or a candidate whose activation has stalled. A candidate
/// still within its activation window is left to finish or roll back.
pub fn retirable(activation_state: &str, created_at: DateTime<Utc>, now: DateTime<Utc>) -> bool {
    match activation_state {
        "active" | "draining" => true,
        "candidate" => now - created_at >= STALLED_CANDIDATE_AFTER,
        _ => false,
    }
}

impl RunningDeploymentStatus {
    pub fn retirable(&self, now: DateTime<Utc>) -> bool {
        retirable(&self.activation_state, self.deployment.created_at, now)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SubmissionRunnerStatus {
    pub runner_id: String,
    pub runner_kind: String,
    pub status: String,
    pub plan_bucket: Option<String>,
    pub plan_key: Option<String>,
    pub plan_digest: Option<String>,
    pub last_error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Topology {
    pub nodes: Vec<TopologyNode>,
    pub edges: Vec<TopologyEdge>,
    pub resources: Vec<ResourceOwner>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TopologyNode {
    pub id: String,
    pub kind: String,
    pub detail: serde_json::Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TopologyEdge {
    pub contract: String,
    pub producer: String,
    pub consumer: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResourceOwner {
    pub resource: String,
    pub owner_id: String,
    pub owner_kind: String,
}

#[cfg(test)]
mod retirement_tests {
    use super::*;

    #[test]
    fn a_candidate_is_retirable_only_once_its_activation_has_stalled() {
        let now = Utc::now();
        assert!(retirable("active", now, now));
        assert!(retirable("draining", now, now));
        assert!(!retirable("inactive", now, now));
        assert!(!retirable("candidate", now - chrono::TimeDelta::minutes(5), now));
        assert!(retirable("candidate", now - STALLED_CANDIDATE_AFTER, now));
        assert!(retirable("candidate", now - chrono::TimeDelta::days(4), now));
    }
}
