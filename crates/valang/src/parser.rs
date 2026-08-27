use std::collections::BTreeMap;

use pest::{Parser, iterators::Pair};
use pest_derive::Parser;

use crate::error::{CompileError, SourceLocation};

#[derive(Parser)]
#[grammar = "virlang.pest"]
struct VirlangParser;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedProgram {
    pub declarations: Vec<ParsedDeclaration>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedDeclaration {
    pub kind: String,
    pub name: String,
    pub fields: BTreeMap<String, String>,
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
        let name = field.next().expect("field has a name").as_str();
        let value = field
            .next()
            .expect("field has a value")
            .as_str()
            .trim()
            .to_owned();
        if fields.insert(name.to_owned(), value).is_some() {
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
