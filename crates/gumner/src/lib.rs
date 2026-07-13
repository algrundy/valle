//! gumpla-ner
//!
//! ONNX-backed mention extraction service for Gumpla.
//!
//! The core contract is deliberately small:
//!
//! ```text
//! text in
//!   ↓
//! ONNX token-classification NER
//!   ↓
//! analytical mention rows out
//! ```
//!
//! Regex/rule extraction does not belong in this binary's NER path. Keep
//! rule-based extraction in separate artifact-specific extractors when needed.

pub mod model;
pub mod types;

pub use model::onnx::{OnnxNerBackend, OnnxNerConfig};
pub use types::{
    ExtractedRows, ExtractionInput, Mention, MentionSource, NerBackend, NerMention, TextSegment,
    deterministic_id, normalize_surface,
};

use anyhow::Result;

pub struct OnnxExtractionEngine {
    backend: OnnxNerBackend,
}

impl OnnxExtractionEngine {
    pub fn new(config: OnnxNerConfig) -> Result<Self> {
        Ok(Self {
            backend: OnnxNerBackend::new(config)?,
        })
    }

    pub async fn extract(&self, input: ExtractionInput) -> Result<ExtractedRows> {
        let mut rows = ExtractedRows::default();

        for segment in &input.segments {
            let mentions = self.backend.extract_mentions(segment).await?;

            rows.mentions.extend(
                mentions
                    .into_iter()
                    .map(|mention| mention.into_mention(&input, segment)),
            );
        }

        Ok(rows)
    }
}
