use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

use crate::vanilla::shoegy_vanilla::ast_vanilla::{FilterCondition, OperationKind, Value};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlannedProgram {
    pub objects: Vec<PlannedObject>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlannedObject {
    pub name: String,
    pub operation: OperationKind,
    pub operation_name: String,
    pub selector: SelectorPlan,
    pub options: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SelectorPlan {
    pub expr: PlannedFilterExpr,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum PlannedFilterExpr {
    Condition(FilterCondition),
    And(Vec<PlannedFilterExpr>),
    Or(Vec<PlannedFilterExpr>),
}
