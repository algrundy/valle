use crate::body::{BodyBuffer, BodyResult};
use crate::frame::{CaptureFrame, Headers};
use anyhow::{Result, anyhow};
use base64::Engine;
use dashmap::DashMap;
use std::sync::Arc;
use tokio::sync::mpsc;
use tracing::{debug, info, warn};

#[derive(Debug, Clone)]
pub struct CompletedFlow {
    pub session_id: String,
    pub flow_id: String,

    pub method: String,
    pub url: String,

    pub request_http_version: String,
    pub request_headers: Headers,
    pub request_body: BodyResult,

    pub response_http_version: String,
    pub status_code: u16,
    pub reason: String,
    pub response_headers: Headers,
    pub response_body: BodyResult,
}

pub struct ArtifactCompleted {
    pub source_id: String,
    pub artifact_kind: String,

    pub bucket: String,
    pub object_key: String,

    pub size_bytes: u64,
    pub sha256: String,

    pub config_hash: String,
    pub completed_at: String,
}

#[derive(Debug)]
struct FlowState {
    session_id: String,
    flow_id: String,
    method: String,
    url: String,
    request_http_version: String,
    response_http_version: String,
    request_headers: Headers,
    response_headers: Headers,
    status_code: u16,
    reason: String,
    request_body: BodyBuffer,
    response_body: BodyBuffer,
    request_done: bool,
    response_done: bool,
}

impl FlowState {
    fn new(session_id: impl Into<String>, flow_id: impl Into<String>) -> Self {
        Self {
            session_id: session_id.into(),
            flow_id: flow_id.into(),
            method: String::new(),
            url: String::new(),
            request_http_version: String::new(),
            response_http_version: String::new(),
            request_headers: Headers::new(),
            response_headers: Headers::new(),
            status_code: 0,
            reason: String::new(),
            request_body: BodyBuffer::new(),
            response_body: BodyBuffer::new(),
            request_done: false,
            response_done: false,
        }
    }

    fn write_body_chunk(&mut self, side: &str, encoded: &str) -> Result<()> {
        let chunk = base64::engine::general_purpose::STANDARD
            .decode(encoded)
            .map_err(|err| anyhow!("decode body chunk: {err}"))?;

        match side {
            "request" => self.request_body.write_chunk(&chunk),
            "response" => self.response_body.write_chunk(&chunk),
            other => return Err(anyhow!("unknown body side: {other}")),
        }

        Ok(())
    }

    fn complete(&self) -> bool {
        self.request_done && self.response_done
    }

    fn into_completed(mut self) -> CompletedFlow {
        CompletedFlow {
            session_id: self.session_id,
            flow_id: self.flow_id,
            method: self.method,
            url: self.url,
            request_http_version: self.request_http_version,
            request_headers: self.request_headers,
            request_body: self.request_body.finish(),
            response_http_version: self.response_http_version,
            status_code: self.status_code,
            reason: self.reason,
            response_headers: self.response_headers,
            response_body: self.response_body.finish(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct CaptureState {
    flows: Arc<DashMap<String, FlowState>>,
    warc_tx: mpsc::Sender<CompletedFlow>,
}

impl CaptureState {
    pub fn new(warc_tx: mpsc::Sender<CompletedFlow>) -> Self {
        Self {
            flows: Arc::new(DashMap::new()),
            warc_tx,
        }
    }

    pub async fn handle_frame(&self, frame: CaptureFrame) -> Result<()> {
        if frame.session_id.is_empty() {
            return Err(anyhow!("frame missing session_id"));
        }

        match frame.payload.kind.as_str() {
            "session_start" => {
                info!(session=%frame.session_id, source=%frame.source, "session started");
                Ok(())
            }
            "session_end" => {
                let session_id = frame.session_id;
                let active = self
                    .flows
                    .iter()
                    .filter(|entry| entry.value().session_id == session_id)
                    .count();

                if active > 0 {
                    warn!(session=%session_id, active, "session ended with active flows");
                } else {
                    info!(session=%session_id, "session ended");
                }
                Ok(())
            }
            _ => self.handle_flow_frame(frame).await,
        }
    }
    async fn handle_flow_frame(&self, frame: CaptureFrame) -> Result<()> {
        let flow_id = frame.payload.flow_id.clone();
        if flow_id.is_empty() {
            return Err(anyhow!(
                "flow frame missing flow_id: {}",
                frame.payload.kind
            ));
        }

        let key = flow_key(&frame.session_id, &flow_id);
        let is_end = frame.payload.kind == "flow_end";

        let should_complete = {
            let mut flow = self
                .flows
                .entry(key.clone())
                .or_insert_with(|| FlowState::new(&frame.session_id, &flow_id));

            match frame.payload.kind.as_str() {
                "flow_start" => {
                    debug!(session=%frame.session_id, flow=%flow_id, "flow start");
                }
                "request_headers" => {
                    flow.method = frame.payload.method;
                    flow.url = frame.payload.url;
                    flow.request_http_version = frame.payload.http_version;
                    flow.request_headers = frame.payload.headers;
                }
                "request_body_chunk" => {
                    flow.write_body_chunk("request", &frame.payload.bytes_base64)?;
                }
                "request_end" => {
                    flow.request_done = true;
                }
                "response_headers" => {
                    flow.status_code = frame.payload.status_code;
                    flow.reason = frame.payload.reason;
                    flow.response_http_version = frame.payload.http_version;
                    flow.response_headers = frame.payload.headers;
                }
                "response_body_chunk" => {
                    flow.write_body_chunk("response", &frame.payload.bytes_base64)?;
                }
                "response_end" => {
                    flow.response_done = true;
                }
                "flow_end" => {
                    if !flow.complete() {
                        warn!(
                            session=%frame.session_id,
                            flow=%flow_id,
                            request_done=flow.request_done,
                            response_done=flow.response_done,
                            "flow ended incomplete"
                        );
                    }
                }
                other => {
                    debug!(kind=%other, "ignored frame kind");
                }
            }

            is_end && flow.complete()
        };

        if should_complete {
            if let Some((_, flow)) = self.flows.remove(&key) {
                self.warc_tx.send(flow.into_completed()).await?;
            }
        }

        Ok(())
    }
}

fn flow_key(session_id: &str, flow_id: &str) -> String {
    format!("{session_id}:{flow_id}")
}
