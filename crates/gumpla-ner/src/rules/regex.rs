use anyhow::Result;
use regex::Regex;

use crate::types::{
    deterministic_id, normalize_surface, EntityRule, ExtractionConfig, ExtractionInput, Mention,
    MentionSource, TextSegment,
};

pub struct RegexMentionExtractor {
    rules: Vec<CompiledEntityRule>,
}

struct CompiledEntityRule {
    rule: EntityRule,
    regex: Regex,
}

impl RegexMentionExtractor {
    pub fn new(config: &ExtractionConfig) -> Result<Self> {
        let mut rules = Vec::new();
        for rule in &config.entity_rules {
            rules.push(CompiledEntityRule {
                rule: rule.clone(),
                regex: Regex::new(&rule.pattern)?,
            });
        }
        Ok(Self { rules })
    }

    pub fn extract(&self, input: &ExtractionInput, segment: &TextSegment) -> Result<Vec<Mention>> {
        let mut mentions = Vec::new();

        for compiled in &self.rules {
            for m in compiled.regex.find_iter(&segment.text) {
                let surface = m.as_str().to_string();
                let normalized = normalize_surface(&surface);
                let mention_id = deterministic_id(&[
                    "mention",
                    &input.artifact_id,
                    &input.document_id,
                    &segment.segment_id,
                    &compiled.rule.entity_type,
                    &normalized,
                    &m.start().to_string(),
                    &m.end().to_string(),
                ]);

                mentions.push(Mention {
                    mention_id,
                    artifact_id: input.artifact_id.clone(),
                    document_id: input.document_id.clone(),
                    surface_text: surface,
                    normalized_text: normalized,
                    entity_type: compiled.rule.entity_type.clone(),
                    candidate_entity_id: None,
                    extractor: compiled.rule.extractor.clone(),
                    source: MentionSource::Regex,
                    confidence: compiled.rule.confidence,
                    char_start: m.start() as u64,
                    char_end: m.end() as u64,
                    evidence_ref: segment.evidence_ref.clone(),
                    observed_at: input.observed_at,
                    properties_json: segment.properties_json.clone(),
                });
            }
        }

        Ok(mentions)
    }
}
