use anyhow::Result;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExtractionInput {
    pub artifact_id: String,
    pub document_id: String,
    pub source_id: Option<String>,
    pub observed_at: DateTime<Utc>,
    pub segments: Vec<TextSegment>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TextSegment {
    pub segment_id: String,
    pub text: String,
    /// Examples: `row:123`, `page:4`, `paragraph:12`, `csv:CAND_NAME:123`.
    pub evidence_ref: String,
    pub properties_json: serde_json::Value,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ExtractedRows {
    pub mentions: Vec<Mention>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Mention {
    pub mention_id: String,
    pub artifact_id: String,
    pub document_id: String,
    pub surface_text: String,
    pub normalized_text: String,
    pub entity_type: String,
    pub candidate_entity_id: Option<String>,
    pub extractor: String,
    pub source: MentionSource,
    pub confidence: f32,
    pub char_start: u64,
    pub char_end: u64,
    pub evidence_ref: String,
    pub observed_at: DateTime<Utc>,
    pub properties_json: serde_json::Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum MentionSource {
    OnnxNer,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NerMention {
    pub surface_text: String,
    pub normalized_text: String,
    pub entity_type: String,
    pub confidence: f32,
    pub char_start: u64,
    pub char_end: u64,
}

impl NerMention {
    pub fn into_mention(self, input: &ExtractionInput, segment: &TextSegment) -> Mention {
        let mention_id = deterministic_id(&[
            "mention",
            &input.artifact_id,
            &input.document_id,
            &segment.segment_id,
            &self.entity_type,
            &self.normalized_text,
            &self.char_start.to_string(),
            &self.char_end.to_string(),
        ]);

        Mention {
            mention_id,
            artifact_id: input.artifact_id.clone(),
            document_id: input.document_id.clone(),
            surface_text: self.surface_text,
            normalized_text: self.normalized_text,
            entity_type: self.entity_type,
            candidate_entity_id: None,
            extractor: "onnx_ner_v1".to_string(),
            source: MentionSource::OnnxNer,
            confidence: self.confidence,
            char_start: self.char_start,
            char_end: self.char_end,
            evidence_ref: segment.evidence_ref.clone(),
            observed_at: input.observed_at,
            properties_json: segment.properties_json.clone(),
        }
    }
}

#[async_trait::async_trait]
pub trait NerBackend {
    async fn extract_mentions(&self, segment: &TextSegment) -> Result<Vec<NerMention>>;
}

pub fn normalize_surface(s: &str) -> String {
    s.trim()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

pub fn deterministic_id(parts: &[&str]) -> String {
    let joined = parts.join("|");
    format!("gx:{}", blake3::hash(joined.as_bytes()).to_hex())
}
