use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LayerId(pub String);
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QueryId(pub String);
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ComparisonId(pub String);
