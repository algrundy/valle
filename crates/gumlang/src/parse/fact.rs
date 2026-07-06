use crate::{
    ast::{
        declaration::{Assignment, FactDecl, Row},
        refuse::Join,
    },
    parse::{
        aux::matching_brace,
        fields::parse_field_ref,
        gfp::{parse_flag, parse_gazetteer},
        syn::ident_parser,
        values::parse_value,
    },
    validation::parse_validate::validate_fact_name,
};
use anyhow::{anyhow, Result};
use chumsky::prelude::*;

pub fn parse_fact_block(input: &str) -> Result<(FactDecl, &str)> {
    let after_kw = input.strip_prefix("fact").unwrap().trim_start();
    let name_end = after_kw
        .find(|c: char| c.is_whitespace() || c == '{')
        .ok_or_else(|| anyhow!("fact missing name"))?;
    let name = after_kw[..name_end].trim();
    if name.is_empty() {
        return Err(anyhow!("fact missing name"));
    }
    validate_fact_name(name)?;

    let after_name = after_kw[name_end..].trim_start();
    let driver = None;

    if !after_name.starts_with('{') {
        return Err(anyhow!("fact `{name}` missing `{{`"));
    }
    let close =
        matching_brace(after_name).ok_or_else(|| anyhow!("fact `{name}` missing closing `}}`"))?;
    let body = &after_name[1..close];
    let next = &after_name[close + 1..];

    let mut fact = FactDecl::named(name);
    fact.driver = driver;
    for raw in body.lines() {
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }
        fact.rows.push(parse_fact_row(line)?);
    }

    Ok((fact, next))
}

pub fn parse_fact_row(line: &str) -> Result<Row> {
    if let Some(rest) = line.strip_prefix("flag ->") {
        return Ok(Row {
            flag: Some(parse_flag(rest.trim())?),
            ..Row::default()
        });
    }

    if line.starts_with("+[") {
        return Ok(Row {
            gazetteer: Some(parse_gazetteer(line)?),
            ..Row::default()
        });
    }

    if let Some((left, right)) = line.split_once("==") {
        return Ok(Row {
            join: Some(Join {
                left: parse_field_ref(left)?,
                right: parse_field_ref(right)?,
            }),
            ..Row::default()
        });
    }

    if let Some((key, value)) = line.split_once(':') {
        let key = key.trim();
        let iden_parser = ident_parser().then_ignore(end());

        iden_parser
            .parse(key)
            .into_result()
            .map_err(|_| anyhow!("invalid assignment key `{key}`"))?;

        return Ok(Row {
            assignment: Some(Assignment {
                key: key.into(),
                value: parse_value(value)?,
            }),
            ..Row::default()
        });
    }

    Err(anyhow!("unrecognized fact row `{line}`"))
}
