use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EntityRow {
    pub entity_id: String,
    pub entity_type: String,
    pub canonical_name: String,
    pub external_id: String,
    pub source_id: String,
    pub source_kind: String,
    pub artifact_id: String,
    pub first_seen: String,
    pub last_seen: String,
    pub observed_at: String,
    pub confidence: String,
    pub properties_json: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EntityAliasRow {
    pub entity_id: String,
    pub alias: String,
    pub normalized_alias: String,
    pub source_id: String,
    pub source_kind: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EntityTopicMembershipRow {
    pub topic_id: String,
    pub entity_id: String,
    pub entity_type: String,
    pub source_id: String,
    pub confidence: f32,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FactRow {
    pub fact_id: String,
    pub fact_type: String,
    pub source_id: String,
    pub source_kind: String,
    pub subject_type: String,
    pub subject_id: String,
    pub predicate: String,
    pub object_type: String,
    pub object_id: String,
    pub value_string: String,
    pub value_number: String,
    pub value_date: String,
    pub observed_at: String,
    pub evidence_ref: String,
    pub confidence: f32,
    pub properties_json: String,
}
