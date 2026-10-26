use std::collections::BTreeMap;

use pest::{Parser, iterators::Pair};
use pest_derive::Parser;

use crate::{
    error::{CompileError, SourceLocation},
    value::Value,
};

#[derive(Parser)]
#[grammar = "valang.pest"]
struct VirlangParser;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedProgram {
    pub declarations: Vec<ParsedDeclaration>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedDeclaration {
    pub kind: String,
    pub name: String,
    pub fields: BTreeMap<String, Value>,
    pub location: SourceLocation,
}

pub fn parse(source: &str) -> Result<ParsedProgram, CompileError> {
    let program = VirlangParser::parse(Rule::program, source)
        .map_err(|error| pest_error(error, source))?
        .next()
        .expect("the program rule always produces one pair");

    let declarations = program
        .into_inner()
        .filter(|pair| pair.as_rule() == Rule::declaration)
        .map(|pair| declaration(pair, source))
        .collect::<Result<_, _>>()?;

    Ok(ParsedProgram { declarations })
}

fn declaration(pair: Pair<'_, Rule>, source: &str) -> Result<ParsedDeclaration, CompileError> {
    let offset = pair.as_span().start();
    let mut parts = pair.into_inner();
    let kind = parts
        .next()
        .expect("declaration has a kind")
        .as_str()
        .to_owned();
    let name = parts
        .next()
        .expect("declaration has a name")
        .as_str()
        .to_owned();
    let mut fields = BTreeMap::new();

    for pair in parts.filter(|pair| pair.as_rule() == Rule::field) {
        let field_offset = pair.as_span().start();
        let mut field = pair.into_inner();
        let name = field.next().expect("field has a name").as_str().to_owned();
        let value_pair = field.next().expect("field has a value");
        let value = value(value_pair, source)?;
        if fields.insert(name.clone(), value).is_some() {
            return Err(CompileError::new(
                format!("duplicate field `{name}`"),
                source,
                field_offset,
            ));
        }
    }

    Ok(ParsedDeclaration {
        kind,
        name,
        fields,
        location: location(source, offset),
    })
}

/// Lowers one matched `value` alternative into the typed model. Each match
/// arm corresponds to one branch of the `value` choice in `valang.pest` —
/// keep the two in sync if the grammar changes.
fn value(pair: Pair<'_, Rule>, source: &str) -> Result<Value, CompileError> {
    match pair.as_rule() {
        Rule::object => {
            let offset = pair.as_span().start();
            let mut entries = BTreeMap::new();
            for entry in pair.into_inner() {
                debug_assert_eq!(entry.as_rule(), Rule::object_entry);
                let entry_offset = entry.as_span().start();
                let mut parts = entry.into_inner();
                let key = parts
                    .next()
                    .expect("object entry has a key")
                    .as_str()
                    .to_owned();
                let inner = parts.next().expect("object entry has a value");
                let inner = value(inner, source)?;
                if entries.insert(key.clone(), inner).is_some() {
                    return Err(CompileError::new(
                        format!("duplicate key `{key}` in object"),
                        source,
                        entry_offset,
                    ));
                }
            }
            let _ = offset;
            Ok(Value::Object(entries))
        }
        Rule::list => {
            let items = pair
                .into_inner()
                .map(|item| value(item, source))
                .collect::<Result<Vec<_>, _>>()?;
            Ok(Value::List(items))
        }
        Rule::quoted => {
            let inner = pair
                .into_inner()
                .next()
                .expect("quoted has an inner_quoted span")
                .as_str();
            Ok(Value::String(unescape(inner)))
        }
        Rule::versioned_ident => {
            let text = pair.as_str();
            let (name, version) = text
                .split_once('@')
                .expect("the versioned_ident grammar rule guarantees exactly one `@` separator");
            Ok(Value::VersionedIdent {
                name: name.to_owned(),
                version: version.to_owned(),
            })
        }
        Rule::boolean => Ok(Value::Bool(pair.as_str() == "true")),
        Rule::number => {
            let text = pair.as_str();
            let parsed = text.parse::<i64>().map_err(|_| {
                CompileError::new(
                    format!("`{text}` is not a valid integer"),
                    source,
                    pair.as_span().start(),
                )
            })?;
            Ok(Value::Int(parsed))
        }
        Rule::float => {
            let text = pair.as_str();
            let parsed = text
                .parse::<f64>()
                .ok()
                .and_then(crate::manifest::FiniteF64::new)
                .ok_or_else(|| {
                    CompileError::new(
                        format!("`{text}` is not a finite decimal number"),
                        source,
                        pair.as_span().start(),
                    )
                })?;
            Ok(Value::Float(parsed))
        }
        Rule::plain_ident => Ok(Value::Ident(pair.as_str().to_owned())),
        Rule::expression => Ok(Value::Expression(pair.as_str().trim().to_owned())),
        other => unreachable!("`value` alternative not handled in lowering: {other:?}"),
    }
}

fn unescape(text: &str) -> String {
    let mut result = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(character) = chars.next() {
        if character == '\\' {
            match chars.next() {
                Some('"') => result.push('"'),
                Some('\\') => result.push('\\'),
                Some('n') => result.push('\n'),
                Some('t') => result.push('\t'),
                Some(other) => {
                    result.push('\\');
                    result.push(other);
                }
                None => result.push('\\'),
            }
        } else {
            result.push(character);
        }
    }
    result
}

fn pest_error(error: pest::error::Error<Rule>, source: &str) -> CompileError {
    use pest::error::InputLocation;

    let offset = match error.location {
        InputLocation::Pos(offset) => offset,
        InputLocation::Span((offset, _)) => offset,
    };
    CompileError::new(format!("invalid Virlang syntax: {error}"), source, offset)
}

fn location(source: &str, offset: usize) -> SourceLocation {
    CompileError::new("", source, offset).location
}

#[cfg(test)]
mod tests {
    use super::*;

    fn field<'a>(program: &'a ParsedProgram, name: &str) -> &'a Value {
        program.declarations[0]
            .fields
            .get(name)
            .unwrap_or_else(|| panic!("missing field `{name}`"))
    }

    #[test]
    fn parses_nested_match_object_with_lists() {
        let source = "system s {\n    version: 1.0.0\n    match: {\n        all: [tracked-company]\n        none: [fetch-disabled]\n    }\n}\n";
        let program = parse(source).unwrap();
        let object = field(&program, "match").as_object().unwrap();
        assert_eq!(
            object.get("all").unwrap().as_list().unwrap(),
            &[Value::Ident("tracked-company".into())]
        );
        assert_eq!(
            object.get("none").unwrap().as_list().unwrap(),
            &[Value::Ident("fetch-disabled".into())]
        );
    }

    #[test]
    fn parses_versioned_idents_in_lists() {
        let source = "world w {\n    version: 1.0.0\n    systems: [a@1.0.0, b@2.0.0]\n}\n";
        let program = parse(source).unwrap();
        let list = field(&program, "systems").as_list().unwrap();
        assert_eq!(list[0].as_versioned(), Some(("a", "1.0.0")));
        assert_eq!(list[1].as_versioned(), Some(("b", "2.0.0")));
    }

    #[test]
    fn falls_back_to_expression_for_restricted_rules() {
        let source = "system s {\n    version: 1.0.0\n    rules: {\n        accept-when: candidate.concept == \"us-gaap:Revenues\"\n        amount-usd: candidate.value\n    }\n}\n";
        let program = parse(source).unwrap();
        let object = field(&program, "rules").as_object().unwrap();
        assert_eq!(
            object.get("accept-when").unwrap().as_expression(),
            Some("candidate.concept == \"us-gaap:Revenues\"")
        );
        assert_eq!(
            object.get("amount-usd").unwrap(),
            &Value::Ident("candidate.value".into())
        );
    }

    #[test]
    fn parses_quoted_strings_and_integers() {
        let source = "facts f {\n    world: w\n    identity: {\n        company-cik: \"0000320193\"\n        fiscal-year: 2025\n    }\n}\n";
        let program = parse(source).unwrap();
        let object = field(&program, "identity").as_object().unwrap();
        assert_eq!(
            object.get("company-cik").unwrap(),
            &Value::String("0000320193".into())
        );
        assert_eq!(object.get("fiscal-year").unwrap().as_int(), Some(2025));
    }

    #[test]
    fn rejects_duplicate_fields() {
        let source = "system s {\n    version: 1.0.0\n    version: 2.0.0\n}\n";
        assert!(parse(source).is_err());
    }

    #[test]
    fn parses_opaque_reference_values() {
        let source = "facts f {\n    world: w\n    evidence: user:document/83af\n}\n";
        let program = parse(source).unwrap();
        assert_eq!(
            field(&program, "evidence"),
            &Value::Ident("user:document/83af".into())
        );
    }
}
