use serde::{Deserialize, Serialize};

use crate::source::structured::mapping::{FieldRef, TemplateSpec};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StructuredSourceSpec {
    pub source_id: String,
    pub source_kind: String,

    pub artifact: ArtifactSpec,
    pub input: InputFormatSpec,

    #[serde(default)]
    pub entities: Vec<EntityDerivationSpec>,

    #[serde(default)]
    pub facts: Vec<FactDerivationSpec>,

    #[serde(default)]
    pub topics: Vec<TopicMembershipSpec>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ArtifactSpec {
    pub bucket: String,
    pub object_key: String,

    #[serde(default)]
    pub big: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "format", rename_all = "snake_case")]
pub enum InputFormatSpec {
    Delimited {
        delimiter: char,
        has_headers: bool,
        #[serde(default)]
        columns: Vec<String>,
    },
    Csv {
        has_headers: bool,
        #[serde(default)]
        columns: Vec<String>,
    },
    Jsonl,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EntityDerivationSpec {
    pub entity_type: String,
    pub entity_id: TemplateSpec,
    pub canonical_name: FieldRef,

    #[serde(default)]
    pub external_id: Option<FieldRef>,

    #[serde(default)]
    pub aliases: Vec<FieldRef>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TopicMembershipSpec {
    pub topic: String,
    pub entity_type: String,

    #[serde(default = "default_confidence")]
    pub confidence: f32,
}

fn default_confidence() -> f32 {
    1.0
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FactDerivationSpec {
    pub fact_type: String,

    #[serde(default)]
    pub fact_id: Option<TemplateSpec>,

    pub subject: FactEntitySide,
    pub predicate: String,
    pub object: FactEntitySide,

    #[serde(default)]
    pub value_string_literal: Option<String>,

    #[serde(default)]
    pub value_string: Option<FieldRef>,

    #[serde(default)]
    pub value_number: Option<FieldRef>,

    #[serde(default)]
    pub value_date: Option<FieldRef>,

    #[serde(default = "default_confidence")]
    pub confidence: f32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FactEntitySide {
    pub entity_type: String,
    pub entity_id: TemplateSpec,

    #[serde(default)]
    pub label: Option<FieldRef>,
}
