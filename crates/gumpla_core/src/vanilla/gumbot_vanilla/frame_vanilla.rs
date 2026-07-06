use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CaptureFrame {
    pub version: u16,
    pub session_id: String,
    pub sequence: u64,
    pub timestamp_utc: String,
    pub source: CaptureSource,
    pub payload: CaptureFramePayload,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CaptureSource {
    Flatfoot,
    Playwright,
    Mitmproxy,
    Test,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CaptureFramePayload {
    SessionStart(SessionStartFrame),
    SessionEnd(SessionEndFrame),

    FlowStart(FlowStartFrame),
    RequestHeaders(RequestHeadersFrame),
    RequestBodyChunk(BodyChunkFrame),
    RequestEnd(FlowSideEndFrame),

    ResponseHeaders(ResponseHeadersFrame),
    ResponseBodyChunk(BodyChunkFrame),
    ResponseEnd(FlowSideEndFrame),

    FlowEnd(FlowEndFrame),

    Artifact(ArtifactFrame),
    Error(ErrorFrame),
    Heartbeat(HeartbeatFrame),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionStartFrame {
    pub job_id: Option<String>,
    pub mode: CaptureMode,
    pub started_url: Option<String>,
    pub operator_label: Option<String>,
    pub user_agent: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CaptureMode {
    Single,
    Trace,
    Manual,
    Test,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionEndFrame {
    pub reason: SessionEndReason,
    pub flow_count: u64,
    pub artifact_count: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionEndReason {
    Completed,
    Cancelled,
    Failed,
    Timeout,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FlowStartFrame {
    pub flow_id: String,
    pub parent_flow_id: Option<String>,
    pub document_url: Option<String>,
    pub frame_url: Option<String>,
    pub resource_type: Option<ResourceType>,
    pub initiator: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ResourceType {
    Document,
    Stylesheet,
    Image,
    Media,
    Font,
    Script,
    Xhr,
    Fetch,
    Websocket,
    Other,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RequestHeadersFrame {
    pub flow_id: String,
    pub method: String,
    pub url: String,
    pub http_version: Option<String>,
    pub headers: HeaderMap,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResponseHeadersFrame {
    pub flow_id: String,
    pub status_code: u16,
    pub reason: Option<String>,
    pub http_version: Option<String>,
    pub headers: HeaderMap,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FlowSide {
    Request,
    Response,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FlowSideEndFrame {
    pub flow_id: String,
    pub side: FlowSide,
    pub body_sha256: Option<String>,
    pub body_size_bytes: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FlowEndFrame {
    pub flow_id: String,
    pub request_complete: bool,
    pub response_complete: bool,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ArtifactFrame {
    pub artifact_id: String,
    pub artifact_type: ArtifactType,
    pub object_key: Option<String>,
    pub bytes_base64: Option<String>,
    pub sha256: Option<String>,
    pub size_bytes: Option<u64>,
    pub media_type: Option<String>,
    pub label: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ArtifactType {
    Screenshot,
    DomSnapshot,
    HtmlSnapshot,
    TraceYaml,
    ConsoleLog,
    Download,
    Other,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ErrorFrame {
    pub flow_id: Option<String>,
    pub message: String,
    pub recoverable: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HeartbeatFrame {
    pub producer_id: String,
    pub message: Option<String>,
}

pub type HeaderMap = BTreeMap<String, Vec<String>>;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BodyChunkFrame {
    pub flow_id: String,
    pub side: FlowSide,
    pub chunk_index: u64,
    pub offset: u64,
    pub bytes_base64: String,
    pub size_bytes: u64,
    pub is_last: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SinkLimits {
    pub max_chunk_bytes: u64,   // e.g. 1 MiB
    pub max_flow_bytes: u64,    // e.g. 100 MiB
    pub max_session_bytes: u64, // e.g. 2 GiB
    pub max_inflight_flows: usize,
}
