pub mod onnx;

use anyhow::Result;

use crate::types::{NerBackend, NerMention, TextSegment};

/// Placeholder backend used by the scaffold and tests.
pub struct NoopNerBackend;

#[async_trait::async_trait]
impl NerBackend for NoopNerBackend {
    async fn extract_mentions(&self, _segment: &TextSegment) -> Result<Vec<NerMention>> {
        Ok(Vec::new())
    }
}
