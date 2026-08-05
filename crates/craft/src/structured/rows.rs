use serde::{Deserialize, Serialize};

/// Canonical row for gumpla.entities.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EntityRow {
    pub entity_id: String,
    pub entity_type: String,
    pub canonical_name: String,
    pub artifact_id: String,
    pub source_kind: String,
    pub source_id: String,
    pub external_id: String,
    pub confidence: String,
    pub observed_at: String,
    pub properties_json: String,
}

/// Canonical row for gumpla.entity_aliases.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EntityAliasRow {
    pub alias_id: String,
    pub entity_id: String,
    pub entity_type: String,
    pub alias: String,
    pub normalized_alias: String,
    pub alias_type: String,
    pub source_type: String,
    pub source_id: String,
    pub confidence: String,
    pub observed_at: String,
    pub properties_json: String,
}

/// Canonical row for gumpla.entity_topic_membership.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EntityTopicMembershipRow {
    pub membership_id: String,
    pub entity_id: String,
    pub entity_type: String,
    pub topic_id: String,
    pub topic_type: String,
    pub confidence: String,
    pub source_type: String,
    pub source_id: String,
    pub observed_at: String,
    pub properties_json: String,
}

/// Canonical row for gumpla.facts.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FactRow {
    pub fact_id: String,
    pub fact_type: String,
    pub artifact_id: String,
    pub subject_type: String,
    pub subject_id: String,
    pub predicate: String,
    pub object_type: String,
    pub object_id: String,
    pub value_string: String,
    pub value_number: String,
    pub value_unit: String,
    pub value_date: String,
    pub confidence: String,
    pub source_kind: String,
    pub source_id: String,
    pub evidence_ref: String,
    pub observed_at: String,
    pub properties_json: String,
}
