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
