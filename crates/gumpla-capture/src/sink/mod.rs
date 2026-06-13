use crate::frame::Headers;
use crate::session::CompletedFlow;
use gumpla_core::source::docs::fact::EvidenceRef;
use serde::{Deserialize, Serialize};

// #[derive(Debug, Clone, Serialize, Deserialize)]
// pub struct EvidenceRef {
//     pub object_key: Option<String>,
//     pub record_id: Option<String>,
//     pub offset: Option<u64>,
//     pub length: Option<u64>,
//     pub payload_digest: Option<String>,
//     pub block_digest: Option<String>,
// }

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CapturedResponse {
    pub capture_id: String,
    pub session_id: String,
    pub flow_id: String,
    pub method: String,
    pub url: String,
    pub status_code: u16,
    pub reason: String,
    pub request_headers: Headers,
    pub response_headers: Headers,
    pub request_body_sha256: String,
    pub response_body_sha256: String,
    pub response_body: Vec<u8>,
    pub content_type: Option<String>,
    pub evidence_ref: EvidenceRef,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum SinkEvent {
    CapturedResponse(CapturedResponse),
}

impl From<CompletedFlow> for CapturedResponse {
    fn from(flow: CompletedFlow) -> Self {
        let content_type = first_header(&flow.response_headers, "content-type");

        Self {
            capture_id: format!("{}:{}", flow.session_id, flow.flow_id),
            session_id: flow.session_id,
            flow_id: flow.flow_id,
            method: flow.method,
            url: flow.url,
            status_code: flow.status_code,
            reason: flow.reason,
            request_headers: flow.request_headers,
            response_headers: flow.response_headers,
            request_body_sha256: flow.request_body.sha256,
            response_body_sha256: flow.response_body.sha256.clone(),
            response_body: flow.response_body.bytes,
            content_type,
            evidence_ref: EvidenceRef {
                object_key: None,
                record_id: None,
                offset: None,
                length: None,
                payload_digest: Some(flow.response_body.sha256),
                block_digest: None,
            },
        }
    }
}

fn first_header(headers: &Headers, key: &str) -> Option<String> {
    headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(key))
        .and_then(|(_, values)| values.first().cloned())
}
