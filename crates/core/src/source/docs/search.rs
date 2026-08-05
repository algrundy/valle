use serde::{Deserialize, Serialize};

use crate::source::docs::fact::EvidenceRef;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SearchDocument {
    pub doc_id: String,

    pub source_id: String,
    pub source_kind: String,

    pub url: String,
    pub title: Option<String>,

    pub content_type: Option<String>,

    pub text: String,

    pub captured_at: Option<String>,

    pub evidence_ref: EvidenceRef,
}
