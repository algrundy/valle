use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{deploy::runtime::RuntimeCleanup, proto::deploy::DeploymentPlan};

/// What happened to one runtime event once it reached the database.
///
/// Every variant here is a *successful* database interaction and therefore
/// safe for the caller to acknowledge on NATS: only a transient database or
/// connectivity error should surface as `Err` and trigger a NAK.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RuntimeEventOutcome {
    /// The event was new, in order, and its projection was applied.
    Applied {
        runner_status: String,
        deployment_status: String,
    },
    /// `event_id` had already been recorded; no projection change was made.
    DuplicateEvent,
    /// A newer or equal sequence for this instance was already recorded.
    StaleSequence,
    /// The event is well-formed but does not apply: unknown deployment,
    /// unknown runner, a world-id mismatch, a plan-digest mismatch, or a
    /// deployment whose desired state is already `stopped`. These are
    /// permanent, not retryable, and must be acknowledged rather than
    /// redelivered forever.
    Rejected(String),
}


#[derive(Debug, Clone, sqlx::FromRow)]
pub struct ActiveRuntimeObservation {
    pub deployment_id: Uuid,
    pub worker_id: String,
    pub instance_id: String,
    pub last_sequence: i64,
    pub last_seen_at: DateTime<Utc>,
}


#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UndeployRequest {
    pub world_id: Option<String>,
    pub deployment_id: Option<Uuid>,
    pub status: String,
    pub deployments_requested: usize,
}

/// Summary of stopping a world or deployment for CLI reporting.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UndeployReport {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub world_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub deployment_id: Option<Uuid>,
    pub status: String,
    pub requested: bool,
    pub completed: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub instances_removed: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub consumers_removed: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Summary of a runtime reconciliation pass.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReconcileReport {
    pub reconciled_deployments: usize,
    pub healthy_instances: usize,
    pub pending_instances: usize,
    pub failed_instances: usize,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub orphaned_instances_removed: Vec<String>,
    pub deployments: Vec<ReconciledDeployment>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReconciledDeployment {
    pub deployment_id: Uuid,
    pub world_id: String,
    pub desired_state: String,
    pub status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cleanup: Option<RuntimeCleanup>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
    pub runners: Vec<ReconciledRunner>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReconciledRunner {
    pub runner_id: String,
    pub status: String,
    pub desired_replicas: u32,
    pub healthy_replicas: u32,
    pub last_error: Option<String>,
}

#[derive(sqlx::FromRow)]
pub struct DeploymentRow {
    pub id: Uuid,
    pub system_id: String,
    pub desired_state: String,
    pub status: String,
    pub deployment_plan: Option<sqlx::types::Json<DeploymentPlan>>,
    #[allow(dead_code)]
    pub runtime_error: Option<String>,
    #[allow(dead_code)]
    pub created_at: DateTime<Utc>,
}

#[derive(sqlx::FromRow)]
pub struct WorkerRow {
    #[allow(dead_code)]
    pub deployment_id: Uuid,
    pub worker_id: String,
    pub desired_replicas: i32,
    pub plan_digest: Option<String>,
    pub status: String,
    pub last_error: Option<String>,
}