use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::document::EvidenceLocator;

/// An observed value awaiting predicate, entity, scope and evidence validation.
/// Extractors cannot write canonical facts directly through this interface.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ExtractionCandidate {
    pub candidate_id: String,
    pub candidate_type: String,
    pub fields: BTreeMap<String, Value>,
    pub evidence: Vec<EvidenceLocator>,
    pub method: ExtractionMethod,
    pub confidence: f32,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ExtractionMethod {
    pub component_id: String,
    pub component_revision: u32,
    pub model_revision: Option<String>,
}
