use serde::{Deserialize, Serialize};
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LoweredCypherQuery {
    pub object_name: String,
    pub cypher: String,
    pub params: Vec<(String, crate::vanilla::shoegy_vanilla::ast_vanilla::Value)>,
}
