//! gumpla-ner
//!
//! Hybrid mention/signal extraction for Gumpla.
//!
//! This crate is intentionally both:
//! - a library used by `gumpla-taskmaster`
//! - a binary used to test extraction against local files
//!
//! The core contract is: text in, analytical rows out.
//! NER does not create canonical entities directly. It emits mentions,
//! keyword hits, and stance signals that can later be linked/analyzed.

pub mod keywords;
pub mod model;
pub mod rules;
pub mod sentiment;
pub mod types;

pub use types::{
    DocumentSignal, ExtractedRows, ExtractionConfig, ExtractionInput, KeywordHit, Mention,
    MentionSource, NerBackend, NerMention, SignalPolarity, TextSegment,
};

use anyhow::Result;
use keywords::KeywordExtractor;
use rules::RegexMentionExtractor;
use sentiment::StanceExtractor;

/// Small, composable extraction engine.
///
/// The first useful implementation is deliberately rule-heavy:
/// regex/rules + keyword dictionaries + stance windows.
/// ONNX-backed token classification can be plugged in behind `NerBackend`.
pub struct NerEngine<B> {
    backend: Option<B>,
    regex: RegexMentionExtractor,
    keywords: KeywordExtractor,
    stance: StanceExtractor,
}

impl<B> NerEngine<B>
where
    B: NerBackend + Send + Sync,
{
    pub fn new(config: ExtractionConfig, backend: Option<B>) -> Result<Self> {
        Ok(Self {
            backend,
            regex: RegexMentionExtractor::new(&config)?,
            keywords: KeywordExtractor::new(config.keyword_rules.clone()),
            stance: StanceExtractor::new(config.stance_rules.clone()),
        })
    }

    pub async fn extract(&self, input: ExtractionInput) -> Result<ExtractedRows> {
        let mut rows = ExtractedRows::default();

        for segment in &input.segments {
            rows.mentions.extend(self.regex.extract(&input, segment)?);
            rows.keyword_hits.extend(self.keywords.extract(&input, segment));

            if let Some(backend) = &self.backend {
                let backend_mentions = backend.extract_mentions(segment).await?;
                rows.mentions
                    .extend(backend_mentions.into_iter().map(|m| m.into_mention(&input, segment)));
            }
        }

        rows.document_signals
            .extend(self.stance.extract(&input, &rows.mentions, &rows.keyword_hits));

        Ok(rows)
    }
}

/// Convenience engine for the current scaffold: rules only, no ONNX backend.
pub type RuleOnlyNerEngine = NerEngine<model::NoopNerBackend>;

pub fn rule_only_engine(config: ExtractionConfig) -> Result<RuleOnlyNerEngine> {
    NerEngine::new(config, Some(model::NoopNerBackend))
}
