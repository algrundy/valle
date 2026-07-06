#[cfg(feature = "serde")]
use serde::{Deserialize, Serialize};

use crate::ast::refuse::RefUse;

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
