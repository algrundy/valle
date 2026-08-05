use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Fact {
    pub fact_id: String,

    pub fact_type: String,

    pub source_id: String,
    pub source_kind: String,

    pub subject: String,
    pub predicate: String,
    pub object: String,

    pub value_string: Option<String>,
    pub value_float: Option<f64>,

    pub event_time: Option<String>,

    pub confidence: f32,

    pub evidence_ref: EvidenceRef,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EvidenceRef {
    pub object_key: Option<String>,

    pub record_id: Option<String>,

    pub offset: Option<u64>,
    pub length: Option<u64>,

    pub payload_digest: Option<String>,
    pub block_digest: Option<String>,
}
