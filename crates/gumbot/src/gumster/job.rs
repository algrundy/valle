use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JobRequest {
    pub source: Option<String>,
    pub flow_id: Option<String>,
    pub start_url: Option<String>,
    #[serde(default)]
    pub inputs: serde_json::Map<String, Value>,
    #[serde(default)]
    pub steps: Vec<Step>,
    pub timeout_ms: Option<u64>,
    pub settle_ms: Option<u64>,
    pub user_agent: Option<String>,
    #[serde(default)]
    pub headers: serde_json::Map<String, Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FlowJob {
    pub session_id: String,
    pub flow_id: String,
    pub source: Option<String>,
    pub start_url: Option<String>,
    #[serde(default)]
    pub inputs: serde_json::Map<String, Value>,
    pub timeout_ms: Option<u64>,
    pub settle_ms: Option<u64>,
    pub user_agent: Option<String>,
    #[serde(default)]
    pub headers: serde_json::Map<String, Value>,
    #[serde(default)]
    pub steps: Vec<Step>,
}

impl JobRequest {
    pub fn into_flow_job(self) -> FlowJob {
        let session_id = Uuid::new_v4().to_string();
        let flow_id = self.flow_id.unwrap_or_else(|| Uuid::new_v4().to_string());

        FlowJob {
            session_id,
            flow_id,
            source: self.source,
            start_url: self.start_url,
            inputs: self.inputs,
            timeout_ms: self.timeout_ms,
            settle_ms: self.settle_ms,
            user_agent: self.user_agent,
            headers: self.headers,
            steps: self.steps,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Step {
    pub id: String,
    pub action: String,
    #[serde(default)]
    pub capture: bool,
    pub capture_kind: Option<String>,
    pub url: Option<String>,
    pub selector: Option<String>,
    pub value: Option<Value>,
    pub name: Option<String>,
    pub path: Option<String>,
    pub attr: Option<String>,
    pub wait_until: Option<String>,
    pub wait_for: Option<String>,
    pub timeout_ms: Option<u64>,
    pub settle_ms: Option<u64>,
    pub indexes: Option<Vec<usize>>,
    pub range: Option<ResultRange>,
    pub limit: Option<usize>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResultRange {
    pub start: usize,
    pub end: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JobResponse {
    pub job_id: String,
    pub status: JobStatus,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobStatus {
    Queued,
    Running,
    Succeeded,
    Failed,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JobRecord {
    pub job_id: String,
    pub status: JobStatus,
    pub flow_job: FlowJob,
    pub queued_at: DateTime<Utc>,
    pub started_at: Option<DateTime<Utc>>,
    pub finished_at: Option<DateTime<Utc>>,
    pub result: Option<Value>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CaptureRequest {
    pub session_id: String,
    pub flow_id: Option<String>,
    pub url: Option<String>,
    pub capture_kind: Option<String>,

    #[serde(default)]
    pub headers: serde_json::Map<String, Value>,
}
