use serde::{Deserialize, Serialize};

/// Messages accepted by gumpla-taskmaster.
///
/// Keep this deliberately transport-agnostic. Today it is newline-delimited JSON
/// over a Unix socket; later it can be NATS, HTTP, or an internal Tokio channel
/// without changing the payload contract.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TaskMessage {
    ArtifactReady(ArtifactReady),
    WarcRolled(WarcRolled),
    NormalizeSource(NormalizeSource),
    ExtractPdfText(ExtractPdfText),
    IndexDocument(IndexDocument),
    RunAnalysis(RunAnalysis),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ArtifactReady {
    pub artifact_id: Option<String>,
    pub source_id: Option<String>,
    pub artifact_kind: Option<String>,
    pub bucket: String,
    pub object_key: String,
    pub size_bytes: Option<u64>,
    pub sha256: Option<String>,
    pub content_type: Option<String>,
    pub config_hash: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WarcRolled {
    pub bucket: String,
    pub object_key: String,
    pub size_bytes: u64,
    pub sha256: String,
    pub flow_count: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NormalizeSource {
    pub artifact_id: Option<String>,
    pub source_id: String,
    pub bucket: String,
    pub object_key: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExtractPdfText {
    pub artifact_id: Option<String>,
    pub bucket: String,
    pub object_key: String,
    pub content_type: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IndexDocument {
    pub document_id: String,
    pub index_name: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunAnalysis {
    pub analysis_id: String,
    pub scope_json: Option<String>,
}
