use std::collections::BTreeMap;

pub struct EntityEmit {
    pub entity_type: String,
    pub entity_id: String,
    pub source_provider: String,
    pub source_dataset: String,
    pub properties: BTreeMap<String, Option<String>>,
}

pub struct RelationEmit {
    pub relation_type: String,
    pub relation_id: String,
    pub from_type: String,
    pub from_id: String,
    pub to_type: String,
    pub to_id: String,
    pub source_provider: String,
    pub source_dataset: String,
    pub properties: BTreeMap<String, Option<String>>,
}
