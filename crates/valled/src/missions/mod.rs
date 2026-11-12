//! Bounded missions: one exclusive acquisition, run to a terminal state.
//!
//! # Transitional ownership (Nils and Eli)
//!
//! Mission and resource coordination belongs to Nils, and sensor control and
//! acquisition to Eli (see `nils/nils.md`). Neither has executable code yet,
//! so the first working path is:
//!
//! - **Coordination (Nils' role)** lives here, inside the Valled daemon,
//!   because Valled already owns durable scheduling and survives client and
//!   VAPI restarts. The state machine and its tables are shaped to move into
//!   Nils Platform/Edge unchanged; nothing outside this module and its VAPI
//!   adapter knows the coordinator's location.
//! - **Acquisition (Eli's role)** is provided by Sact `vrf`, invoked through
//!   the ordinary service lane. Vrf owns RF semantics, the kernel device lock
//!   and evidence commits; this module never interprets RF requests.
//!
//! # Lifecycle
//!
//! ```text
//! accepted ──schedule──▶ dispatched ──worker started──▶ running ──result──▶ completed
//!    │                       │                            │
//!    │ cancel/deadline       └──────── cancel/deadline ───┴──▶ stopping ──outcome/grace──▶ cancelled | expired
//!    ▼                                                         (dead letter without stop) ──▶ failed
//! cancelled | expired
//! ```
//!
//! VAPI inserts `accepted` missions and records cancellation requests. Only
//! [`coordinator::MissionCoordinator`] advances state, from PostgreSQL rows
//! and from job outcomes observed on JetStream ([`observe`]); both survive a
//! Valled restart because the rows and the durable consumers do. Exclusive
//! use of a physical resource is a partial unique index over active missions.

pub mod coordinator;
pub mod observe;
pub mod store;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;
use valle_core::{jobs::TypedObjectRef, transport::PublishedOutput};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MissionState {
    /// Durably accepted; not yet scheduled.
    Accepted,
    /// A job is admitted and queued for a worker.
    Dispatched,
    /// A worker has started the job.
    Running,
    /// Cancellation or the deadline has been signalled; awaiting the outcome.
    Stopping,
    Completed,
    Failed,
    Cancelled,
    Expired,
}

impl MissionState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Accepted => "accepted",
            Self::Dispatched => "dispatched",
            Self::Running => "running",
            Self::Stopping => "stopping",
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
            Self::Expired => "expired",
        }
    }

    pub fn parse(value: &str) -> anyhow::Result<Self> {
        Ok(match value {
            "accepted" => Self::Accepted,
            "dispatched" => Self::Dispatched,
            "running" => Self::Running,
            "stopping" => Self::Stopping,
            "completed" => Self::Completed,
            "failed" => Self::Failed,
            "cancelled" => Self::Cancelled,
            "expired" => Self::Expired,
            other => anyhow::bail!("unknown mission state `{other}`"),
        })
    }

    pub fn is_terminal(self) -> bool {
        matches!(
            self,
            Self::Completed | Self::Failed | Self::Cancelled | Self::Expired
        )
    }
}

/// Why an active mission is being stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StopCause {
    Requested,
    Deadline,
}

impl StopCause {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Requested => "requested",
            Self::Deadline => "deadline",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "requested" => Some(Self::Requested),
            "deadline" => Some(Self::Deadline),
            _ => None,
        }
    }

    /// The terminal state a stop of this cause ends in.
    pub fn terminal(self) -> MissionState {
        match self {
            Self::Requested => MissionState::Cancelled,
            Self::Deadline => MissionState::Expired,
        }
    }
}

/// What a client asks for. Everything here is checked before acceptance.
#[derive(Debug, Clone)]
pub struct NewMission {
    pub mission_id: Uuid,
    pub space_id: String,
    pub idempotency_key: String,
    pub composition_id: String,
    pub composition_revision: i64,
    pub world_id: String,
    pub system_id: String,
    pub binding_id: String,
    pub resource_key: String,
    pub input: TypedObjectRef,
    pub parameters: serde_json::Value,
    pub deadline_at: DateTime<Utc>,
}

impl NewMission {
    /// Digest of the request's meaning, excluding generated identity.
    pub fn request_digest(&self) -> anyhow::Result<String> {
        let canonical = serde_json::to_vec(&(
            &self.composition_id,
            self.composition_revision,
            &self.world_id,
            &self.system_id,
            &self.binding_id,
            &self.input,
            &self.parameters,
        ))?;
        Ok(blake3::hash(&canonical).to_hex().to_string())
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Mission {
    pub mission_id: Uuid,
    pub space_id: String,
    pub composition_id: String,
    pub composition_revision: i64,
    pub world_id: String,
    pub system_id: String,
    pub binding_id: String,
    pub resource_key: String,
    pub input: TypedObjectRef,
    pub parameters: serde_json::Value,
    pub state: MissionState,
    pub detail: Option<String>,
    pub deadline_at: DateTime<Utc>,
    pub cancel_requested_at: Option<DateTime<Utc>>,
    pub stop_cause: Option<StopCause>,
    pub stop_signalled_at: Option<DateTime<Utc>>,
    pub execution_id: String,
    pub trace_id: String,
    pub job_id: Option<String>,
    pub dispatch_id: Option<Uuid>,
    pub outputs: Option<Vec<PublishedOutput>>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub finished_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MissionEvent {
    pub sequence: i64,
    pub state: String,
    pub detail: Option<String>,
    pub occurred_at: DateTime<Utc>,
}
