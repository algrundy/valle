use crate::types::{
    deterministic_id, DocumentSignal, ExtractionInput, KeywordHit, Mention, SignalPolarity,
    StanceRule,
};

/// Rule-based targeted stance scaffold.
///
/// This is not generic sentiment. It tries to produce rows like:
/// `document/segment is critical/supportive/risky toward X`.
pub struct StanceExtractor {
    rules: Vec<StanceRule>,
}

impl StanceExtractor {
    pub fn new(rules: Vec<StanceRule>) -> Self {
        Self { rules }
    }

    pub fn extract(
        &self,
        input: &ExtractionInput,
        mentions: &[Mention],
        keyword_hits: &[KeywordHit],
    ) -> Vec<DocumentSignal> {
        let mut signals = Vec::new();

        // Scaffold behavior: if a stance keyword and a mention share an evidence_ref,
        // emit a targeted stance signal. Later this should become token-window based.
        for mention in mentions {
            for keyword in keyword_hits {
                if mention.evidence_ref != keyword.evidence_ref {
                    continue;
                }

                for rule in &self.rules {
                    if !keyword.keyword.eq_ignore_ascii_case(&rule.term) {
                        continue;
                    }

                    let signal_id = deterministic_id(&[
                        "document_signal",
                        &input.artifact_id,
                        &input.document_id,
                        &mention.evidence_ref,
                        &mention.normalized_text,
                        &rule.term,
                    ]);

                    signals.push(DocumentSignal {
                        signal_id,
                        artifact_id: input.artifact_id.clone(),
                        document_id: input.document_id.clone(),
                        signal_type: "stance".to_string(),
                        target_entity_id: mention.candidate_entity_id.clone(),
                        target_surface_text: Some(mention.surface_text.clone()),
                        polarity: rule.polarity.clone(),
                        score: rule.score,
                        extractor: "stance_rules_v1".to_string(),
                        evidence_ref: mention.evidence_ref.clone(),
                        observed_at: input.observed_at,
                        properties_json: serde_json::json!({
                            "keyword": keyword.keyword,
                            "keyword_type": keyword.keyword_type,
                            "mention_id": mention.mention_id,
                        }),
                    });
                }
            }
        }

        // Document-level fallback: keyword present but no target entity.
        for keyword in keyword_hits {
            for rule in &self.rules {
                if !keyword.keyword.eq_ignore_ascii_case(&rule.term) {
                    continue;
                }

                let signal_id = deterministic_id(&[
                    "document_signal",
                    &input.artifact_id,
                    &input.document_id,
                    &keyword.evidence_ref,
                    "untargeted",
                    &rule.term,
                ]);

                signals.push(DocumentSignal {
                    signal_id,
                    artifact_id: input.artifact_id.clone(),
                    document_id: input.document_id.clone(),
                    signal_type: "stance".to_string(),
                    target_entity_id: None,
                    target_surface_text: None,
                    polarity: rule.polarity.clone(),
                    score: rule.score * 0.5,
                    extractor: "stance_rules_v1".to_string(),
                    evidence_ref: keyword.evidence_ref.clone(),
                    observed_at: input.observed_at,
                    properties_json: serde_json::json!({
                        "keyword": keyword.keyword,
                        "keyword_type": keyword.keyword_type,
                        "targeted": false,
                    }),
                });
            }
        }

        signals
    }
}

#[allow(dead_code)]
fn polarity_label(p: &SignalPolarity) -> &'static str {
    match p {
        SignalPolarity::Critical => "critical",
        SignalPolarity::Supportive => "supportive",
        SignalPolarity::Neutral => "neutral",
        SignalPolarity::Risk => "risk",
        SignalPolarity::Unknown => "unknown",
    }
}
