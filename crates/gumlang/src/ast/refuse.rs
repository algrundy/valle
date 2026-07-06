#[cfg(feature = "serde")]
use serde::{Deserialize, Serialize};

#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[derive(Debug, Clone, PartialEq)]
pub struct RefUse {
    pub sigil: char,
    pub source: String,
    pub field: Option<String>,
    pub path: Vec<String>,
}

#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[derive(Debug, Clone, PartialEq)]
pub struct Join {
    pub left: FieldRef,
    pub right: FieldRef,
}

#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[derive(Debug, Clone, PartialEq)]
pub struct FieldRef {
    pub source: String,
    pub field: String,
    pub raw: String,
}

impl FieldRef {
    pub fn new(
        source: impl Into<String>,
        field: impl Into<String>,
        raw: impl Into<String>,
    ) -> Self {
        Self {
            source: source.into(),
            field: field.into(),
            raw: raw.into(),
        }
    }
}

#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[derive(Debug, Clone, PartialEq)]
pub struct Flag {
    pub field: String,
    pub predicate: Predicate,
}

#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[derive(Debug, Clone, PartialEq)]
pub struct Predicate {
    pub raw: String,
    pub op: String,
    pub pattern: String,
}

impl Predicate {
    pub fn raw(raw: impl Into<String>) -> Self {
        let raw = raw.into();
        let (op, pattern) = if raw == "!empty" {
            ("not_empty".into(), String::new())
        } else if let Some(rest) = raw.strip_prefix('!') {
            ("not_match".into(), rest.to_string())
        } else {
            ("match".into(), raw.clone())
        };
        Self { raw, op, pattern }
    }
}

#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[derive(Debug, Clone, PartialEq)]
pub struct Gazetteer {
    pub path: String,
    pub confidence: f32,
}
