//! The typed value model produced by the parser.
//!
//! Schema v3 kept every field body as a raw string and left lowering code
//! to re-parse brackets, `@`-versions, and comma lists by hand
//! (`str::split`, `rsplit_once('@')`, `trim_matches('"')`...). That's the
//! thing this module replaces: `Value` is what the grammar actually
//! recognized a field body *as*, decided once, in one place.

use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Value {
    /// A plain identifier, dotted path, or opaque reference token —
    /// `sec.gov`, `candidate.value`, `user:document/83af...`.
    Ident(String),
    /// `name@version`, e.g. `annual-revenue@1.0.0`.
    VersionedIdent { name: String, version: String },
    /// A double-quoted string literal, unescaped.
    String(String),
    /// A bare integer literal.
    Int(i64),
    /// A decimal literal with one decimal point, e.g. `12.5`.
    Float(crate::manifest::FiniteF64),
    /// `true` / `false`.
    Bool(bool),
    /// `[ ... ]`, recursively typed.
    List(Vec<Value>),
    /// `{ ... }`, recursively typed.
    Object(BTreeMap<String, Value>),
    /// A restricted rule expression this compiler deliberately does not
    /// interpret (e.g. a fact compiler's `accept-when: candidate.concept
    /// == "us-gaap:Revenues"`). Kept verbatim, trimmed. See the grammar
    /// comment on `expression` in `valang.pest` for why this exists as its
    /// own shape instead of falling into `Ident`/`String`.
    Expression(String),
}

impl Value {
    /// A human name for error messages (`expected an identifier, found a list`).
    pub fn kind_name(&self) -> &'static str {
        match self {
            Value::Ident(_) => "an identifier",
            Value::VersionedIdent { .. } => "a versioned identifier (`name@version`)",
            Value::String(_) => "a string",
            Value::Int(_) => "an integer",
            Value::Float(_) => "a decimal number",
            Value::Bool(_) => "a boolean",
            Value::List(_) => "a list",
            Value::Object(_) => "an object",
            Value::Expression(_) => "an expression",
        }
    }

    /// Textual content for `Ident` or `String` — the common case of "I just
    /// want the text," regardless of whether it was quoted.
    pub fn as_text(&self) -> Option<&str> {
        match self {
            Value::Ident(value) | Value::String(value) => Some(value),
            _ => None,
        }
    }

    #[allow(dead_code)] // kept as part of the accessor surface for this type
    pub fn as_int(&self) -> Option<i64> {
        match self {
            Value::Int(value) => Some(*value),
            _ => None,
        }
    }

    #[allow(dead_code)] // kept as part of the accessor surface for this type
    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Value::Bool(value) => Some(*value),
            _ => None,
        }
    }

    #[allow(dead_code)] // kept as part of the accessor surface for this type
    pub fn as_list(&self) -> Option<&[Value]> {
        match self {
            Value::List(values) => Some(values),
            _ => None,
        }
    }

    pub fn as_object(&self) -> Option<&BTreeMap<String, Value>> {
        match self {
            Value::Object(entries) => Some(entries),
            _ => None,
        }
    }

    /// `(name, version)` for a `VersionedIdent`. Deliberately does not fall
    /// back to treating a bare `Ident` as "unversioned" — callers that
    /// accept either should match on both variants explicitly, so it's
    /// visible at the call site which one they actually got.
    #[allow(dead_code)] // kept as part of the accessor surface for this type
    pub fn as_versioned(&self) -> Option<(&str, &str)> {
        match self {
            Value::VersionedIdent { name, version } => Some((name, version)),
            _ => None,
        }
    }

    #[allow(dead_code)] // kept as part of the accessor surface for this type
    pub fn as_expression(&self) -> Option<&str> {
        match self {
            Value::Expression(text) => Some(text),
            _ => None,
        }
    }

    /// Renders any value back to a single line of Valang-ish source text.
    /// Used for two things: preserving freeform `with`/`rules` entries in
    /// the manifest's string-keyed configuration maps without inventing a
    /// second serialization for `Value`, and error messages.
    pub fn render(&self) -> String {
        match self {
            Value::Ident(value) => value.clone(),
            Value::VersionedIdent { name, version } => format!("{name}@{version}"),
            Value::String(value) => format!("{value:?}"),
            Value::Int(value) => value.to_string(),
            Value::Float(value) => value.to_source(),
            Value::Bool(value) => value.to_string(),
            Value::List(values) => {
                let items = values.iter().map(Value::render).collect::<Vec<_>>();
                format!("[{}]", items.join(", "))
            }
            Value::Object(entries) => {
                let items = entries
                    .iter()
                    .map(|(key, value)| format!("{key}: {}", value.render()))
                    .collect::<Vec<_>>();
                format!("{{{}}}", items.join(", "))
            }
            Value::Expression(text) => text.clone(),
        }
    }
}
