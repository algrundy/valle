use crate::{
    ast::value::ValueExpr,
    parse::{
        aux::{matching_bracket, split_top_level_commas},
        fields::{field_value_parser, typed_field_parser},
        gfp::classify_call_parser,
        source::{source_call_parser, source_ref_parser},
    },
};
use anyhow::{anyhow, Result};
use chumsky::prelude::*;

fn scan_embedded_values(raw: &str) -> Result<Vec<ValueExpr>> {
    let mut values = Vec::new();
    let bytes = raw.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        let ch = bytes[i] as char;
        if ch == '$' {
            let Some(open_rel) = raw[i..].find('{') else {
                // `$source` provenance references are handled when they appear as standalone values.
                i += 1;
                continue;
            };
            let open = i + open_rel;
            let Some(close_rel) = matching_bracket(&raw[open..], '{', '}') else {
                return Err(anyhow!("unclosed embedded value in `{raw}`"));
            };
            let close = open + close_rel;
            let piece = &raw[i..=close];
            if let Ok(v) = typed_field_parser().parse(piece).into_result() {
                values.push(v);
            } else if let Ok(v) = field_value_parser().parse(piece).into_result() {
                values.push(v);
            }
            i = close + 1;
            continue;
        }

        if ch == '@' || ch == '~' {
            let Some(open_rel) = raw[i..].find('(') else {
                i += 1;
                continue;
            };
            let open = i + open_rel;
            let Some(close_rel) = matching_bracket(&raw[open..], '(', ')') else {
                return Err(anyhow!("unclosed embedded value in `{raw}`"));
            };
            let close = open + close_rel;
            let piece = &raw[i..=close];
            if ch == '@' {
                if let Ok(v) = typed_field_parser().parse(piece).into_result() {
                    values.push(v);
                } else if let Ok(v) = field_value_parser().parse(piece).into_result() {
                    values.push(v);
                }
            } else if let Ok(v) = classify_call_parser().parse(piece).into_result() {
                values.push(v);
            } else if let Ok(v) = source_call_parser().parse(piece).into_result() {
                values.push(v);
            }
            i = close + 1;
            continue;
        }
        i += 1;
    }
    Ok(values)
}

fn parse_value_inner(raw: &str) -> Result<ValueExpr> {
    if raw.is_empty() {
        return Err(anyhow!("empty value expression"));
    }

    if raw.starts_with('[') {
        let close = matching_bracket(raw, '[', ']')
            .ok_or_else(|| anyhow!("bad array expression `{raw}`"))?;
        if raw[close + 1..].trim().is_empty() {
            let inner = &raw[1..close];
            let items = split_top_level_commas(inner)
                .into_iter()
                .filter(|s| !s.trim().is_empty())
                .map(parse_value_inner)
                .collect::<Result<Vec<_>>>()?;
            return Ok(ValueExpr::array(items, raw));
        }
    }

    if let Ok(v) = classify_call_parser().parse(raw).into_result() {
        return Ok(v);
    }
    if let Ok(v) = source_call_parser().parse(raw).into_result() {
        return Ok(v);
    }
    if let Ok(v) = typed_field_parser().parse(raw).into_result() {
        return Ok(v);
    }
    if let Ok(v) = field_value_parser().parse(raw).into_result() {
        return Ok(v);
    }
    if let Ok(v) = source_ref_parser().parse(raw).into_result() {
        return Ok(v);
    }

    // Compound assignment like `company $f2{cik}`.
    // Keep the full raw phrase, but parse embedded refs for validation/planning.
    let refs = scan_embedded_values(raw)?;
    if !refs.is_empty() {
        return Ok(ValueExpr::compound(raw, refs));
    }

    Ok(ValueExpr::literal(raw))
}

pub fn parse_value(input: &str) -> Result<ValueExpr> {
    parse_value_inner(input.trim())
}
