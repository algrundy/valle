use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FieldRef {
    /// Pull directly from the current primary input row.
    #[serde(default)]
    pub field: Option<String>,

    /// Pull from a configured lookup table using a key on the current row.
    #[serde(default, alias = "from_lookup")]
    pub lookup: Option<LookupFieldRef>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LookupFieldRef {
    /// Name under `lookups:` in the source YAML.
    pub table: String,

    /// Field on the primary row used to select the lookup row.
    pub key_field: String,

    /// Field from the lookup row to return.
    pub value_field: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TemplateSpec {
    pub template: String,
}
