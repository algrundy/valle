#[cfg(feature = "serde")]
use serde::{Deserialize, Serialize};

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
    pub family: String,
    /// Driver is inferred from fact evidence references.
    /// Old explicit driver syntax is intentionally no longer part of preferred gumlang.
    pub driver: Option<String>,
    pub rows: Vec<Row>,
}

impl FactDecl {
    pub fn named(family: impl Into<String>) -> Self {
        Self {
            family: family.into(),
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
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Row {
    pub assignment: Option<Assignment>,
    pub join: Option<Join>,
    pub flag: Option<Flag>,
    pub gazetteer: Option<Gazetteer>,
}

#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[derive(Debug, Clone, PartialEq)]
pub struct Assignment {
    pub key: String,
    pub value: ValueExpr,
}

/// A small, open-ended value record.
///
/// This avoids a closed `enum Expr` while still making values legible:
/// - kind = "field", "call", "array", "literal", "typed", "classify", "compound"
/// - source/field/path/labels/items are populated only when meaningful
/// - raw preserves the exact-ish original surface for diagnostics and fallback execution
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ValueExpr {
    pub kind: String,
    pub raw: String,
    pub source: Option<String>,
    pub field: Option<String>,
    pub path: Vec<String>,
    pub type_name: Option<String>,
    pub labels: Vec<String>,
    pub items: Vec<ValueExpr>,
}

impl ValueExpr {
    pub fn literal(raw: impl Into<String>) -> Self {
        let raw = raw.into();
        Self {
            kind: "literal".into(),
            raw,
            ..Self::default()
        }
    }

    pub fn compound(raw: impl Into<String>, items: Vec<ValueExpr>) -> Self {
        let raw = raw.into();
        Self {
            kind: "compound".into(),
            raw,
            items,
            ..Self::default()
        }
    }

    pub fn field(
        source: impl Into<String>,
        field: impl Into<String>,
        raw: impl Into<String>,
    ) -> Self {
        Self {
            kind: "field".into(),
            raw: raw.into(),
            source: Some(source.into()),
            field: Some(field.into()),
            ..Self::default()
        }
    }

    pub fn typed_field(
        source: impl Into<String>,
        field: impl Into<String>,
        type_name: impl Into<String>,
        raw: impl Into<String>,
    ) -> Self {
        Self {
            kind: "typed".into(),
            raw: raw.into(),
            source: Some(source.into()),
            field: Some(field.into()),
            type_name: Some(type_name.into()),
            ..Self::default()
        }
    }

    pub fn source_ref(source: impl Into<String>, raw: impl Into<String>) -> Self {
        Self {
            kind: "source_ref".into(),
            raw: raw.into(),
            source: Some(source.into()),
            ..Self::default()
        }
    }

    pub fn call(source: impl Into<String>, path: Vec<String>, raw: impl Into<String>) -> Self {
        Self {
            kind: "call".into(),
            raw: raw.into(),
            source: Some(source.into()),
            path,
            ..Self::default()
        }
    }

    pub fn classify(
        source: impl Into<String>,
        path: Vec<String>,
        labels: Vec<String>,
        raw: impl Into<String>,
    ) -> Self {
        Self {
            kind: "classify".into(),
            raw: raw.into(),
            source: Some(source.into()),
            path,
            labels,
            ..Self::default()
        }
    }

    pub fn array(items: Vec<ValueExpr>, raw: impl Into<String>) -> Self {
        Self {
            kind: "array".into(),
            raw: raw.into(),
            items,
            ..Self::default()
        }
    }

    pub fn refs(&self) -> Vec<RefUse> {
        let mut out = Vec::new();
        self.collect_refs(&mut out);
        out
    }

    fn collect_refs(&self, out: &mut Vec<RefUse>) {
        if let Some(source) = &self.source {
            // Preferred gumlang binding syntax is `$source{field}` / `$source`.
            // Keep `@source(field)` readable for older files during the transition.
            let sigil = if self.kind == "call" || self.kind == "classify" {
                '~'
            } else if self.raw.trim_start().starts_with('$') {
                '$'
            } else {
                '@'
            };
            out.push(RefUse {
                sigil,
                source: source.clone(),
                field: self.field.clone(),
                path: self.path.clone(),
            });
        }
        for item in &self.items {
            item.collect_refs(out);
        }
    }
}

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
