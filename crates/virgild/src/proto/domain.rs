use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;
use virgil_core::{
    components::{ComponentDescriptor, HostCapability},
    context::ExecutionContext,
    jobs::{ResolvedJob, TypedObjectRef},
    objects::SignedObjectRef,
    plans::StageLimits,
};

/// An immutable catalog entry created from a Vact release. The descriptor is
/// embedded for typed resolution while `descriptor_ref` preserves the exact
/// signed evidence the worker must retrieve and verify.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ComponentRelease {
    pub component_id: String,
    pub version: String,
    pub descriptor_ref: SignedObjectRef,
    pub descriptor: ComponentDescriptor,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DispatchJob {
    /// Internal database/outbox identity. The worker sees `resolved.id`.
    pub dispatch_id: Uuid,
    pub subsystem: String,
    pub resolved: ResolvedJob,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone)]
pub struct ScheduleRequest {
    pub execution: ExecutionContext,
    pub subsystem: String,
    pub stage_id: String,
    pub component_id: String,
    pub version: Option<String>,
    pub inputs: Vec<TypedObjectRef>,
    pub capabilities: std::collections::BTreeSet<HostCapability>,
    pub limits: StageLimits,
    pub idempotency_key: String,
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
pub struct VirlangSubmission {
    pub id: Uuid,
    pub source: String,
    pub source_digest: String,
    pub profile: String,
    pub author_plane: String,
    pub tenant_id: Option<String>,
    pub submitted_by: String,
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
