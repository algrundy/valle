use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub type Headers = BTreeMap<String, Vec<String>>;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CaptureFrame {
    pub version: u16,
    pub session_id: String,
    pub sequence: u64,
    pub timestamp_utc: String,
    pub source: String,
    pub payload: CaptureFramePayload,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CaptureFramePayload {
    pub kind: String,

    #[serde(default)]
    pub flow_id: String,
    #[serde(default)]
    pub side: String,

    #[serde(default)]
    pub method: String,
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub http_version: String,
    #[serde(default)]
    pub headers: Headers,

    #[serde(default)]
    pub status_code: u16,
    #[serde(default)]
    pub reason: String,

    #[serde(default)]
    pub chunk_index: u64,
    #[serde(default)]
    pub offset: u64,
    #[serde(default)]
    pub bytes_base64: String,
    #[serde(default)]
    pub size_bytes: u64,
    #[serde(default)]
    pub is_last: bool,

    #[serde(default)]
    pub error: String,
}

impl CaptureFrame {
    pub fn route_key(&self) -> String {
        if !self.payload.flow_id.is_empty() {
            format!("{}:{}", self.session_id, self.payload.flow_id)
        } else {
            self.session_id.clone()
        }
    }
}
