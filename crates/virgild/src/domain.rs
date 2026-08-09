use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContentDigest {
    pub algorithm: String,
    pub value: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignedArtifactRef {
    pub bucket: String,
    pub key: String,
    pub digest: ContentDigest,
    pub size_bytes: u64,
    pub signing_key_id: Option<String>,
    #[serde(default)]
    pub signature: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ComponentRelease {
    pub component_id: String,
    pub version: String,
    pub abi: String,
    pub artifact: SignedArtifactRef,
    pub input_contracts: Vec<String>,
    pub output_contracts: Vec<String>,
    pub capabilities: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "scope", rename_all = "snake_case")]
pub enum ExecutionScope {
    System,
    Tenant { tenant_id: Uuid },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct JobInput {
    pub contract: String,
    pub object: SignedArtifactRef,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DispatchJob {
    pub job_id: Uuid,
    pub execution_id: Uuid,
    pub scope: ExecutionScope,
    pub subsystem: String,
    pub component: SignedArtifactRef,
    pub component_id: String,
    pub component_version: String,
    pub inputs: Vec<JobInput>,
    #[serde(default)]
    pub configuration: serde_json::Value,
    pub attempt: u32,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone)]
pub struct ScheduleRequest {
    pub execution_id: Uuid,
    pub scope: ExecutionScope,
    pub subsystem: String,
    pub component_id: String,
    pub version: Option<String>,
    pub inputs: Vec<JobInput>,
    pub configuration: serde_json::Value,
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct OutboxMessage {
    pub id: Uuid,
    pub subject: String,
    pub payload: serde_json::Value,
    pub attempts: i32,
}
