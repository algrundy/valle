use std::collections::{BTreeMap, BTreeSet};

use pest::{Parser, iterators::Pair};
use pest_derive::Parser;
use serde::{Deserialize, Serialize};

use crate::{
    error::{CompileError, SourceLocation},
    manifest::{
        Capability, DeclarationKind, FieldValue, MANIFEST_SCHEMA_VERSION, ManifestDeclaration,
        VirlangManifest,
    },
    validate,
};

#[derive(Parser)]
#[grammar = "virlang.pest"]
struct VirlangParser;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LanguageProfile {
    Virgil,
    Felix,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuthorPlane {
    System,
    Workspace,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CompileOptions {
    pub profile: LanguageProfile,
    pub author_plane: AuthorPlane,
}

impl CompileOptions {
    pub const fn system(profile: LanguageProfile) -> Self {
        Self {
            profile,
            author_plane: AuthorPlane::System,
        }
    }

    pub const fn workspace(profile: LanguageProfile) -> Self {
        Self {
            profile,
            author_plane: AuthorPlane::Workspace,
        }
    }
}

struct ParsedDeclaration {
    id: String,
    kind: DeclarationKind,
    fields: BTreeMap<String, FieldValue>,
    location: SourceLocation,
}

pub fn compile(source: &str, options: CompileOptions) -> Result<VirlangManifest, CompileError> {
    let parsed = parse(source)?;
    let mut ids = BTreeSet::new();
    let mut declarations = Vec::with_capacity(parsed.len());
    let mut required_capabilities = BTreeSet::new();

    for parsed in parsed {
        if !ids.insert(parsed.id.clone()) {
            return Err(at(
                source,
                parsed.location,
                format!("duplicate declaration `{}`", parsed.id),
            ));
        }
        validate::context(parsed.kind, options, source, parsed.location)?;
        let declaration = lower(parsed, source)?;
        required_capabilities.extend(declaration.capabilities.iter().copied());
        declarations.push(declaration);
    }

    validate::system(&declarations, options.author_plane, source)?;
    let source_digest = digest(source.as_bytes());
    let unsigned = serde_json::to_vec(&(
        MANIFEST_SCHEMA_VERSION,
        options.profile,
        options.author_plane,
        &source_digest,
        &declarations,
        &required_capabilities,
    ))
    .map_err(|error| {
        CompileError::new(format!("could not serialize manifest: {error}"), source, 0)
    })?;

    Ok(VirlangManifest {
        schema_version: MANIFEST_SCHEMA_VERSION,
        profile: options.profile,
        author_plane: options.author_plane,
        source_digest,
        manifest_digest: digest(&unsigned),
        declarations,
        required_capabilities,
    })
}

fn parse(source: &str) -> Result<Vec<ParsedDeclaration>, CompileError> {
    let program = VirlangParser::parse(Rule::program, source)
        .map_err(|error| syntax_error(error, source))?
        .next()
        .expect("program always produces one pair");
    program
        .into_inner()
        .filter(|pair| pair.as_rule() == Rule::declaration)
        .map(|pair| parse_declaration(pair, source))
        .collect()
}

fn parse_declaration(
    pair: Pair<'_, Rule>,
    source: &str,
) -> Result<ParsedDeclaration, CompileError> {
    let location = SourceLocation::at(source, pair.as_span().start());
    let mut parts = pair.into_inner();
    let kind = DeclarationKind::from_keyword(parts.next().expect("declaration has kind").as_str());
    let id = parts
        .next()
        .expect("declaration has id")
        .as_str()
        .to_owned();
    let mut fields = BTreeMap::new();

    for pair in parts.filter(|part| part.as_rule() == Rule::field) {
        let offset = pair.as_span().start();
        let mut field = pair.into_inner();
        let name = field.next().expect("field has name").as_str().to_owned();
        let value = parse_value(field.next().expect("field has value"), source)?;
        if fields.insert(name.clone(), value).is_some() {
            return Err(CompileError::new(
                format!("duplicate field `{name}`"),
                source,
                offset,
            ));
        }
    }

    Ok(ParsedDeclaration {
        id,
        kind,
        fields,
        location,
    })
}

fn parse_value(pair: Pair<'_, Rule>, source: &str) -> Result<FieldValue, CompileError> {
    let value = pair.into_inner().next().expect("value has content");
    match value.as_rule() {
        Rule::quoted => Ok(FieldValue::Text(unquote(
            value.as_str(),
            source,
            value.as_span().start(),
        )?)),
        Rule::bare => {
            let value = value.as_str().trim();
            match value {
                "true" => Ok(FieldValue::Boolean(true)),
                "false" => Ok(FieldValue::Boolean(false)),
                _ => match value.parse() {
                    Ok(number) => Ok(FieldValue::Number(number)),
                    Err(_) => Ok(FieldValue::Text(value.to_owned())),
                },
            }
        }
        Rule::list => value
            .into_inner()
            .filter(|item| item.as_rule() == Rule::list_item)
            .map(|item| {
                let item = item.into_inner().next().expect("list item has content");
                match item.as_rule() {
                    Rule::quoted => unquote(item.as_str(), source, item.as_span().start()),
                    Rule::list_bare => Ok(item.as_str().trim().to_owned()),
                    _ => unreachable!("list items are quoted or bare"),
                }
            })
            .collect::<Result<_, _>>()
            .map(FieldValue::List),
        _ => unreachable!("value grammar is exhaustive"),
    }
}

fn unquote(value: &str, source: &str, offset: usize) -> Result<String, CompileError> {
    serde_json::from_str(value)
        .map_err(|error| CompileError::new(format!("invalid string: {error}"), source, offset))
}

fn lower(mut parsed: ParsedDeclaration, source: &str) -> Result<ManifestDeclaration, CompileError> {
    let revision = match parsed.fields.remove("revision") {
        None => 1,
        Some(FieldValue::Number(value)) if value > 0 => value,
        Some(_) => {
            return Err(at(
                source,
                parsed.location,
                "revision must be a positive integer",
            ));
        }
    };
    let dependencies = match parsed.fields.remove("depends_on") {
        None => BTreeSet::new(),
        Some(FieldValue::List(values)) => values.into_iter().collect(),
        Some(_) => return Err(at(source, parsed.location, "depends_on must be a list")),
    };

    validate::declaration(
        parsed.kind,
        &parsed.id,
        &mut parsed.fields,
        source,
        parsed.location,
    )?;
    let capabilities = parsed.kind.capabilities().iter().copied().collect();
    let encoded = serde_json::to_vec(&(
        &parsed.id,
        parsed.kind,
        revision,
        &dependencies,
        &capabilities,
        &parsed.fields,
    ))
    .map_err(|error| {
        at(
            source,
            parsed.location,
            format!("could not serialize declaration: {error}"),
        )
    })?;

    Ok(ManifestDeclaration {
        id: parsed.id,
        kind: parsed.kind,
        revision,
        digest: digest(&encoded),
        dependencies,
        capabilities,
        fields: parsed.fields,
        source_location: parsed.location,
    })
}

fn syntax_error(error: pest::error::Error<Rule>, source: &str) -> CompileError {
    use pest::error::InputLocation;
    let offset = match error.location {
        InputLocation::Pos(offset) | InputLocation::Span((offset, _)) => offset,
    };
    CompileError::new(format!("invalid Virlang syntax: {error}"), source, offset)
}

fn at(source: &str, location: SourceLocation, message: impl Into<String>) -> CompileError {
    CompileError::new(message, source, location.offset)
}

fn digest(bytes: &[u8]) -> String {
    format!("blake3:{}", blake3::hash(bytes).to_hex())
}

#[allow(dead_code)]
fn _capability_type_check(_: Capability) {}
