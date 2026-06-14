//! ONNX NER backend placeholder.
//!
//! Intended production shape:
//! - Hugging Face tokenizer in Rust
//! - ONNX Runtime session for token classification
//! - BIO label decode into `NerMention`
//!
//! Keep this isolated from taskmaster. Taskmaster should only know the
//! `NerBackend` trait, not ONNX sessions, tensors, tokenizer quirks, etc.

use anyhow::{bail, Result};

use crate::types::{NerBackend, NerMention, TextSegment};

#[derive(Debug, Clone)]
pub struct OnnxNerConfig {
    pub model_path: String,
    pub tokenizer_path: String,
    pub labels_path: Option<String>,
}

pub struct OnnxNerBackend {
    #[allow(dead_code)]
    config: OnnxNerConfig,
}

impl OnnxNerBackend {
    pub fn new(config: OnnxNerConfig) -> Result<Self> {
        Ok(Self { config })
    }
}

#[async_trait::async_trait]
impl NerBackend for OnnxNerBackend {
    async fn extract_mentions(&self, _segment: &TextSegment) -> Result<Vec<NerMention>> {
        bail!("ONNX backend scaffolded but not implemented yet")
    }
}
