use std::collections::BTreeMap;

use serde::Deserialize;

#[derive(Debug, Clone, Deserialize)]
pub struct ColumnSpec {
    pub field: &'static str,
    pub column: &'static str,
    pub optional: bool,
}

/*

YAML APPROACH


*/
#[derive(Debug, Clone, Deserialize)]
pub struct ExportSpec {
    pub source: SourceSpec,
    pub nodes: Vec<NodeSpec>,
    pub edges: Vec<EdgeSpec>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct SourceSpec {
    pub provider: String,
    pub dataset: String,
    pub delimiter: String,
    pub headers: bool,
}

#[derive(Debug, Clone, Deserialize)]
pub struct NodeSpec {
    pub label: String,
    pub id: Vec<ColumnRef>,
    pub properties: BTreeMap<String, ColumnRef>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct EdgeSpec {
    pub label: String,

    pub from_label: String,
    pub from_id: Vec<ColumnRef>,

    pub to_label: String,
    pub to_id: Vec<ColumnRef>,

    pub edge_id: Vec<ColumnRef>,

    pub properties: BTreeMap<String, ColumnRef>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
pub enum ColumnRef {
    Header(String),
    Index(usize),
}
