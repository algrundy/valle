use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CypherQuery {
    pub object_name: String,
    pub cypher: String,
    pub operation: String,
    pub params: BTreeMap<String, CypherValue>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum CypherValue {
    String(String),
    Number(f64),
    Bool(bool),
}
