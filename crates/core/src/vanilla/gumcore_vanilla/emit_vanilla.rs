use crate::vanilla::gumcore_vanilla::tratyp_vanilla::Props;

#[derive(Debug, Clone, Default)]
pub struct NodeEmit {
    pub label: String,
    pub id: String,
    pub source_provider: String,
    pub source_dataset: String,
    pub properties: Props,
}

#[derive(Debug, Clone, Default)]
pub struct EdgeEmit {
    pub label: String,
    pub id: String,

    pub from_label: String,
    pub from_id: String,

    pub to_label: String,
    pub to_id: String,

    pub source_provider: String,
    pub source_dataset: String,

    pub properties: Props,
}

#[derive(Debug, Default, Clone)]
pub struct OliverEmit {
    pub nodes: Vec<NodeEmit>,
    pub edges: Vec<EdgeEmit>,
}
