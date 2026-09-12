use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub enum InstanceProbe {
    Healthy {
        instance_id: String,
        instance_name: String,
    },
    Pending {
        instance_id: String,
        instance_name: String,
    },
    Failed {
        instance_name: String,
        reason: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RunnerInstance {
    pub replica: u32,
    pub instance_id: String,
    pub instance_name: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExpectedInstance {
    pub deployment_id: Uuid,
    pub world_id: String,
    pub runner_id: String,
    pub replica: u32,
    /// The live replica target this instance is expected against — read
    /// fresh from PostgreSQL's `desired_replicas`, never from the immutable
    /// deployment plan's original baseline. A repair must validate against
    /// this, not against a stale "initial desired" value.
    pub target_replicas: u32,
    pub plan_digest: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RunnerOutcome {
    pub runner_id: String,
    pub health: RunnerHealth,
    pub instances: Vec<RunnerInstance>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum RunnerHealth {
    Healthy,
    Failed { reason: String },
}

impl RunnerHealth {
    pub fn failed(reason: impl Into<String>) -> Self {
        Self::Failed {
            reason: reason.into(),
        }
    }

    pub fn status(&self) -> &'static str {
        match self {
            Self::Healthy => "healthy",
            Self::Failed { .. } => "failed",
        }
    }

    pub fn reason(&self) -> Option<&str> {
        match self {
            Self::Healthy => None,
            Self::Failed { reason } => Some(reason),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuntimeCleanup {
    pub instances_removed: Vec<String>,
    pub consumers_removed: Vec<String>,
}

/// Whether a draining deployment's consumers have finished delivering and
/// acknowledging every in-flight message. `drained` is true only when every
/// runner's consumer reports zero pending and zero ack-pending messages (a
/// missing consumer counts as already drained, the same idempotent
/// tolerance used elsewhere for a consumer already removed by a previous
/// partial pass).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct DrainStatus {
    pub drained: bool,
    pub runners: Vec<RunnerDrainStatus>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RunnerDrainStatus {
    pub runner_id: String,
    pub num_pending: u64,
    pub num_ack_pending: usize,
    pub error: Option<String>,
}
