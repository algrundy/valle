use pest::iterators::Pair;
use pest::Parser;
use pest_derive::Parser;

use crate::ast::*;
use crate::{ParseError, Span};

#[derive(Parser)]
#[grammar = "gumlang.pest"]
struct GumParser;

pub fn parse_file(source: &str) -> Result<GumFile, ParseError> {
    let mut parsed = GumParser::parse(Rule::file, source).map_err(map_pest_error)?;
    let file = parsed.next().expect("file rule always yields one pair");

    let mut declarations = Vec::new();
    let mut blocks = Vec::new();

    for pair in file.into_inner() {
        match pair.as_rule() {
            Rule::declaration => declarations.push(parse_declaration(single_inner(pair)?)?),
            Rule::block => blocks.push(parse_block(single_inner(pair)?, source)?),
            Rule::EOI => {}
            rule => return Err(unexpected(rule, pair_span(&pair))),
        }
    }

    Ok(GumFile { declarations, blocks })
}

fn parse_declaration(pair: Pair<'_, Rule>) -> Result<Declaration, ParseError> {
    let span = pair_span(&pair);
    match pair.as_rule() {
        Rule::structured_source | Rule::unstructured_source | Rule::symbols_source => {
            let rule = pair.as_rule();
            let mut inner = pair.into_inner();
            let alias = required(&mut inner, "source alias", span)?.as_str().to_owned();
            let location_pair = required(&mut inner, "source location", span)?;
            let location = strip_brackets(location_pair.as_str()).to_owned();
            let declaration = SourceDecl { alias, location, span };
            Ok(match rule {
                Rule::structured_source => Declaration::StructuredSource(declaration),
                Rule::unstructured_source => Declaration::UnstructuredSource(declaration),
                Rule::symbols_source => Declaration::Symbols(declaration),
                _ => unreachable!(),
            })
        }
        Rule::gazetteer => {
            let mut inner = pair.into_inner();
            let path = required(&mut inner, "gazetteer path", span)?.as_str().trim().to_owned();
            let weight_pair = required(&mut inner, "gazetteer weight", span)?;
            let weight = weight_pair.as_str().parse::<f64>().map_err(|error| {
                ParseError::new(format!("invalid gazetteer weight: {error}"), pair_span(&weight_pair))
            })?;
            Ok(Declaration::Gazetteer(GazetteerDecl { path, weight, span }))
        }
        rule => Err(unexpected(rule, span)),
    }
}

fn parse_block(pair: Pair<'_, Rule>, source: &str) -> Result<Block, ParseError> {
    match pair.as_rule() {
        Rule::flow_block => parse_flow(pair),
        Rule::fact_block => parse_generic(pair, source, BlockKind::Fact).map(Block::Fact),
        Rule::query_block => parse_generic(pair, source, BlockKind::Query).map(Block::Query),
        Rule::search_block => parse_generic(pair, source, BlockKind::Search).map(Block::Search),
        Rule::compare_block => parse_generic(pair, source, BlockKind::Compare).map(Block::Compare),
        Rule::view_block => parse_generic(pair, source, BlockKind::View).map(Block::View),
        Rule::action_block => parse_generic(pair, source, BlockKind::Action).map(Block::Action),
        Rule::gumline_block => parse_generic(pair, source, BlockKind::Gumline).map(Block::Gumline),
        Rule::symbols_block => parse_generic(pair, source, BlockKind::Symbols).map(Block::Symbols),
        rule => Err(unexpected(rule, pair_span(&pair))),
    }
}

fn parse_generic(pair: Pair<'_, Rule>, _source: &str, kind: BlockKind) -> Result<GenericBlock, ParseError> {
    let span = pair_span(&pair);
    let mut inner = pair.into_inner();
    let first = required(&mut inner, "block body", span)?;

    let (name, body_pair) = if first.as_rule() == Rule::generic_body {
        (String::new(), first)
    } else {
        let body = required(&mut inner, "block body", span)?;
        (first.as_str().to_owned(), body)
    };

    let raw = body_pair.as_str();
    let body = raw
        .strip_prefix('{')
        .and_then(|value| value.strip_suffix('}'))
        .unwrap_or(raw)
        .to_owned();

    Ok(GenericBlock { kind, name, body, span })
}

fn parse_flow(pair: Pair<'_, Rule>) -> Result<Block, ParseError> {
    let span = pair_span(&pair);
    let mut inner = pair.into_inner();
    let name = required(&mut inner, "flow name", span)?.as_str().to_owned();
    let mut fields = Vec::new();
    let mut steps = Vec::new();
    let mut hooks = Vec::new();

    for item in inner {
        match item.as_rule() {
            Rule::field => fields.push(parse_field(item)?),
            Rule::flow_step => steps.push(parse_step(item)?),
            Rule::hook => hooks.push(parse_hook(item)?),
            rule => return Err(unexpected(rule, pair_span(&item))),
        }
    }

    Ok(Block::Flow(FlowBlock { name, fields, steps, hooks, span }))
}

fn parse_step(pair: Pair<'_, Rule>) -> Result<FlowStep, ParseError> {
    let span = pair_span(&pair);
    let mut inner = pair.into_inner();
    let name = required(&mut inner, "step name", span)?.as_str().to_owned();
    let fields = inner.map(parse_field).collect::<Result<Vec<_>, _>>()?;
    Ok(FlowStep { name, fields, span })
}

fn parse_field(pair: Pair<'_, Rule>) -> Result<Field, ParseError> {
    let span = pair_span(&pair);
    let mut inner = pair.into_inner();
    let name = required(&mut inner, "field name", span)?.as_str().to_owned();
    let value = parse_value(required(&mut inner, "field value", span)?)?;
    Ok(Field { name, value, span })
}

fn parse_value(pair: Pair<'_, Rule>) -> Result<Value, ParseError> {
    let span = pair_span(&pair);
    match pair.as_rule() {
        Rule::string => unquote(pair.as_str()).map(Value::String).map_err(|message| ParseError::new(message, span)),
        Rule::number => Ok(Value::Number(pair.as_str().to_owned())),
        Rule::duration => Ok(Value::Duration(pair.as_str().to_owned())),
        Rule::boolean => Ok(Value::Boolean(pair.as_str() == "true")),
        Rule::qualified_name => Ok(Value::Identifier(pair.as_str().to_owned())),
        Rule::binding => Ok(Value::Binding(pair.as_str().to_owned())),
        Rule::raw_value => Ok(Value::Raw(pair.as_str().trim().to_owned())),
        Rule::array => pair.into_inner().map(parse_value).collect::<Result<Vec<_>, _>>().map(Value::Array),
        Rule::object => pair.into_inner().map(parse_field).collect::<Result<Vec<_>, _>>().map(Value::Object),
        rule => Err(unexpected(rule, span)),
    }
}

fn parse_hook(pair: Pair<'_, Rule>) -> Result<Hook, ParseError> {
    let span = pair_span(&pair);
    let mut inner = pair.into_inner();
    let event_pair = required(&mut inner, "hook event", span)?;
    let target_kind = required(&mut inner, "hook target kind", span)?.as_str().to_owned();
    let target = required(&mut inner, "hook target", span)?.as_str().to_owned();
    let condition = inner.next().map(|condition| {
        condition.into_inner().next().map(|raw| raw.as_str().trim().to_owned()).unwrap_or_default()
    });

    let event = match event_pair.as_str() {
        "complete" => HookEvent::Complete,
        "failure" => HookEvent::Failure,
        "success" => HookEvent::Success,
        other => HookEvent::Named(other.to_owned()),
    };

    Ok(Hook { event, target_kind, target, condition, span })
}

fn single_inner(pair: Pair<'_, Rule>) -> Result<Pair<'_, Rule>, ParseError> {
    let span = pair_span(&pair);
    pair.into_inner().next().ok_or_else(|| ParseError::new("expected nested grammar item", span))
}

fn required<'a>(
    inner: &mut pest::iterators::Pairs<'a, Rule>,
    expected: &str,
    span: Span,
) -> Result<Pair<'a, Rule>, ParseError> {
    inner.next().ok_or_else(|| ParseError::new(format!("expected {expected}"), span))
}

fn pair_span(pair: &Pair<'_, Rule>) -> Span {
    let span = pair.as_span();
    Span::new(span.start(), span.end())
}

fn unexpected(rule: Rule, span: Span) -> ParseError {
    ParseError::new(format!("unexpected grammar rule: {rule:?}"), span)
}

fn strip_brackets(value: &str) -> &str {
    value.strip_prefix('[').and_then(|value| value.strip_suffix(']')).unwrap_or(value)
}

fn unquote(value: &str) -> Result<String, &'static str> {
    let value = value.strip_prefix('"').and_then(|value| value.strip_suffix('"')).ok_or("invalid string literal")?;
    let mut output = String::with_capacity(value.len());
    let mut chars = value.chars();
    while let Some(character) = chars.next() {
        if character == '\\' {
            let escaped = chars.next().ok_or("unterminated escape sequence")?;
            output.push(match escaped {
                'n' => '\n',
                'r' => '\r',
                't' => '\t',
                '"' => '"',
                '\\' => '\\',
                other => other,
            });
        } else {
            output.push(character);
        }
    }
    Ok(output)
}

fn map_pest_error(error: pest::error::Error<Rule>) -> ParseError {
    use pest::error::InputLocation;
    let span = match error.location {
        InputLocation::Pos(position) => Span::new(position, position),
        InputLocation::Span((start, end)) => Span::new(start, end),
    };
    ParseError::new(error.to_string(), span)
}
