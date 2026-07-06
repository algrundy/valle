use crate::{
    ast::{declaration::SourceDecl, value::ValueExpr},
    parse::{
        aux::{matching_bracket, path_parser},
        syn::ident_parser,
    },
};
use anyhow::{anyhow, Result};
use chumsky::prelude::*;

pub fn parse_source_decl(input: &str) -> Result<(SourceDecl, &str)> {
    let kind = if input.starts_with("#{") {
        "structured"
    } else {
        "unstructured"
    };
    let close_alias = input
        .find('}')
        .ok_or_else(|| anyhow!("source declaration missing `}}`"))?;
    let alias = input[2..close_alias].trim().to_string();

    ident_parser()
        .then_ignore(end())
        .parse(alias.as_str())
        .into_result()
        .map_err(|_| anyhow!("invalid source alias `{alias}`"))?;

    let after_alias = input[close_alias + 1..].trim_start();
    if !after_alias.starts_with('[') {
        return Err(anyhow!("source `{alias}` missing `[` locator"));
    }
    let close_loc = matching_bracket(after_alias, '[', ']')
        .ok_or_else(|| anyhow!("source `{alias}` missing `]`"))?;
    let locator = after_alias[1..close_loc].trim().to_string();
    let next = &after_alias[close_loc + 1..];

    Ok((
        SourceDecl {
            kind: kind.to_string(),
            alias,
            locator,
        },
        next,
    ))
}

pub fn source_ref_parser<'src>(
) -> impl Parser<'src, &'src str, ValueExpr, extra::Err<Rich<'src, char>>> + Clone {
    let dollar = just('$')
        .ignore_then(ident_parser())
        .map(|source| ValueExpr::source_ref(source, format!("${}", source)));
    let at = just('@')
        .ignore_then(ident_parser())
        .map(|source| ValueExpr::source_ref(source, format!("@{}", source)));
    dollar.or(at).then_ignore(end())
}

pub fn source_call_parser<'src>(
) -> impl Parser<'src, &'src str, ValueExpr, extra::Err<Rich<'src, char>>> + Clone {
    just('~')
        .ignore_then(ident_parser())
        .then(path_parser().delimited_by(just('('), just(')')))
        .then_ignore(end())
        .map(|(source, path)| {
            let path_s = path.join(".");
            ValueExpr::call(source, path, format!("~{}({})", source, path_s))
        })
}
