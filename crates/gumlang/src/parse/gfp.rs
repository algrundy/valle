use crate::{
    ast::{
        prog::Program,
        refuse::{Flag, Gazetteer, Predicate},
        value::ValueExpr,
    },
    parse::{
        aux::{matching_bracket, path_parser, preview, strip_comments},
        fact::parse_fact_block,
        source::parse_source_decl,
        syn::{ident_parser, string_lit_parser},
    },
    validation::parse_validate::validate_program_sources,
};
use anyhow::{anyhow, Result};
use chumsky::prelude::*;

pub fn parse_program(input: &str) -> Result<Program> {
    // Thin but meaningful parser:
    // - top-level and fact rows are directive-dispatched for speed and simplicity
    // - row payloads are parsed into typed records with chumsky where it helps
    // - values are open-ended `ValueExpr` structs, not enum-heavy AST nodes
    let mut program = Program::new();
    let cleaned = strip_comments(input);
    let mut rest = cleaned.as_str();

    loop {
        rest = rest.trim_start();
        if rest.is_empty() {
            break;
        }

        if rest.starts_with("#{") || rest.starts_with("~{") {
            let (src, next) = parse_source_decl(rest)?;
            program.sources.push(src);
            rest = next;
            continue;
        }

        if rest.starts_with("fact") {
            let (fact, next) = parse_fact_block(rest)?;
            program.facts.push(fact);
            rest = next;
            continue;
        }

        return Err(anyhow!("unexpected gumlang input near: {}", preview(rest)));
    }

    validate_program_sources(&program)?;
    Ok(program)
}

pub fn parse_flag(input: &str) -> Result<Flag> {
    let mut parts = input.splitn(2, char::is_whitespace);
    let field = parts.next().unwrap_or_default().trim();
    let predicate = parts.next().unwrap_or_default().trim();
    if field.is_empty() || predicate.is_empty() {
        return Err(anyhow!("bad flag row `{input}`"));
    }
    ident_parser()
        .then_ignore(end())
        .parse(field)
        .into_result()
        .map_err(|_| anyhow!("invalid flag field `{field}`"))?;
    Ok(Flag {
        field: field.into(),
        predicate: Predicate::raw(predicate),
    })
}

pub fn parse_gazetteer(line: &str) -> Result<Gazetteer> {
    let close =
        matching_bracket(line, '[', ']').ok_or_else(|| anyhow!("bad gazetteer row `{line}`"))?;
    let inner = &line[2..close];
    let mut parts = inner.rsplitn(2, ',');
    let confidence = parts.next().unwrap_or_default().trim().parse::<f32>()?;
    let path = parts
        .next()
        .unwrap_or_default()
        .trim()
        .trim_matches('"')
        .to_string();
    if path.is_empty() {
        return Err(anyhow!("gazetteer row missing path `{line}`"));
    }
    Ok(Gazetteer { path, confidence })
}
pub fn classify_call_parser<'src>(
) -> impl Parser<'src, &'src str, ValueExpr, extra::Err<Rich<'src, char>>> + Clone {
    let labels = string_lit_parser()
        .separated_by(just(',').padded())
        .allow_trailing()
        .collect::<Vec<_>>()
        .delimited_by(just('[').padded(), just(']').padded());

    just('~')
        .ignore_then(ident_parser())
        .then(
            path_parser()
                .then_ignore(just("->").padded())
                .then(labels)
                .delimited_by(just('('), just(')')),
        )
        .then_ignore(end())
        .map(|(source, (path, labels))| {
            let path_s = path.join(".");
            let labels_s = labels
                .iter()
                .map(|s| format!("\"{}\"", s))
                .collect::<Vec<_>>()
                .join(", ");
            ValueExpr::classify(
                source,
                path,
                labels,
                format!("~{}({} -> [{}])", source, path_s, labels_s),
            )
        })
}
