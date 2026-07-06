#[cfg(feature = "serde")]
use serde::{Deserialize, Serialize};

use crate::ast::{refuse::{Flag, Gazetteer, Join}, value::ValueExpr};

#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[derive(Debug, Clone, PartialEq)]
pub struct SourceDecl {
    /// "structured" for #{x}[...], "unstructured" for ~{x}[...].
    /// Kept as a string deliberately: no enum expansion tax.
    pub kind: String,
    pub alias: String,
    pub locator: String,
}

#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[derive(Debug, Clone, PartialEq)]
pub struct FactDecl {
    pub family_name: String,
    pub driver: Option<String>,
    pub rows: Vec<Row>,
}

impl FactDecl {
    pub fn named(family: impl Into<String>) -> Self {
        Self {
            family_name: family.into(),
            driver: None,
            rows: Vec::new(),
        }
    }

    pub fn assignments(&self) -> impl Iterator<Item = &Assignment> {
        self.rows.iter().filter_map(|r| r.assignment.as_ref())
    }

    pub fn joins(&self) -> impl Iterator<Item = &Join> {
        self.rows.iter().filter_map(|r| r.join.as_ref())
    }

    pub fn flags(&self) -> impl Iterator<Item = &Flag> {
        self.rows.iter().filter_map(|r| r.flag.as_ref())
    }

    pub fn gazetteers(&self) -> impl Iterator<Item = &Gazetteer> {
        self.rows.iter().filter_map(|r| r.gazetteer.as_ref())
    }
}

#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[derive(Debug, Clone, PartialEq)]
pub struct Assignment {
    pub key: String,
    pub value: ValueExpr,
}

#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Row {
    pub assignment: Option<Assignment>,
        pub join: Option<Join>,
    pub flag: Option<Flag>,
    pub gazetteer: Option<Gazetteer>,
}
