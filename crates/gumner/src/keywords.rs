use crate::types::{deterministic_id, ExtractionInput, KeywordHit, KeywordRule, TextSegment};

pub struct KeywordExtractor {
    rules: Vec<KeywordRule>,
}

impl KeywordExtractor {
    pub fn new(rules: Vec<KeywordRule>) -> Self {
        Self { rules }
    }

    pub fn extract(&self, input: &ExtractionInput, segment: &TextSegment) -> Vec<KeywordHit> {
        let lower = segment.text.to_lowercase();
        let mut hits = Vec::new();

        for rule in &self.rules {
            let keyword_lower = rule.keyword.to_lowercase();
            if lower.contains(&keyword_lower) {
                let keyword_hit_id = deterministic_id(&[
                    "keyword_hit",
                    &input.artifact_id,
                    &input.document_id,
                    &segment.segment_id,
                    &rule.keyword_type,
                    &keyword_lower,
                ]);

                hits.push(KeywordHit {
                    keyword_hit_id,
                    artifact_id: input.artifact_id.clone(),
                    document_id: input.document_id.clone(),
                    keyword: rule.keyword.clone(),
                    keyword_type: rule.keyword_type.clone(),
                    score: rule.score,
                    extractor: "keyword_rules_v1".to_string(),
                    evidence_ref: segment.evidence_ref.clone(),
                    observed_at: input.observed_at,
                    properties_json: segment.properties_json.clone(),
                });
            }
        }

        hits
    }
}
