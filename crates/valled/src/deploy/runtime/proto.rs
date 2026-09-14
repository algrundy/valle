use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RunnerInstance {
    pub replica: u32,
    pub instance_id: String,
    pub instance_name: String,
}

/// One runner's live convergence target, read fresh from PostgreSQL
/// (`deployment_workers.desired_replicas`) rather than from the immutable
/// deployment plan's original baseline.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunnerTarget {
    pub runner_id: String,
    pub desired_replicas: u32,
    /// The plan digest the recorded runner is pinned to. When present, the
    /// actuator refuses to converge a runner whose immutable plan has moved
    /// underneath the recorded state.
    pub plan_digest: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum RunnerObservationStatus {
    Healthy,
    Starting,
    Failed { reason: String },
}

impl RunnerObservationStatus {
    pub fn failed(reason: impl Into<String>) -> Self {
        Self::Failed {
            reason: reason.into(),
        }
    }

    pub fn status(&self) -> &'static str {
        match self {
            Self::Healthy => "healthy",
            Self::Starting => "starting",
            Self::Failed { .. } => "failed",
        }
    }

    pub fn reason(&self) -> Option<&str> {
        match self {
            Self::Healthy | Self::Starting => None,
            Self::Failed { reason } => Some(reason),
        }
    }
}

/// What one ordinary reconciliation pass observed about a runner after the
/// controller's desired state was restored. Kubernetes owns the pods; this
/// reports the controller's convergence rather than a per-replica verdict.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RunnerObservation {
    pub runner_id: String,
    pub desired_replicas: u32,
    pub ready_replicas: u32,
    pub status: RunnerObservationStatus,
    pub instances: Vec<RunnerInstance>,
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn health_maps_to_recorded_status() {
        assert_eq!(RunnerHealth::Healthy.status(), "healthy");
        assert_eq!(RunnerHealth::Healthy.reason(), None);

        let failed = RunnerHealth::failed("image is missing");
        assert_eq!(failed.status(), "failed");
        assert_eq!(failed.reason(), Some("image is missing"));
    }

    #[test]
    fn observation_status_maps_to_recorded_status() {
        assert_eq!(RunnerObservationStatus::Healthy.status(), "healthy");
        assert_eq!(RunnerObservationStatus::Starting.status(), "starting");
        assert_eq!(RunnerObservationStatus::Starting.reason(), None);

        let failed = RunnerObservationStatus::failed("ReplicaFailure");
        assert_eq!(failed.status(), "failed");
        assert_eq!(failed.reason(), Some("ReplicaFailure"));
    }
}
