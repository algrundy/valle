#[cfg(feature = "serde")]
use serde::{Deserialize, Serialize};

use crate::ast::declaration::{FactDecl, SourceDecl};

/// Parsed gumlang program.
///
/// This is intentionally close to the execution surface, not a full compiler AST.
/// Gumlang is a runtime plan language, so most nodes are small records with
/// inspectable strings plus typed fields where the runtime needs structure.
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[derive(Debug, Clone, PartialEq)]
pub struct Program {
    pub sources: Vec<SourceDecl>,
    pub facts: Vec<FactDecl>,
}

impl Program {
    pub fn new() -> Self {
        Self {
            sources: Vec::new(),
            facts: Vec::new(),
        }
    }
}

impl Default for Program {
    fn default() -> Self {
        Self::new()
    }
}
