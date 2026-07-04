use crate::model::*;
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

pub fn parse_value(input: &str) -> Result<ValueExpr> {
    parse_value_inner(input.trim())
}

pub fn parse_field_ref(input: &str) -> Result<FieldRef> {
    let raw = input.trim();
    let parsed = field_ref_parser().parse(raw).into_result();
    parsed.map_err(|errs| anyhow!("bad field ref `{raw}`: {}", format_errors(errs)))
}

fn validate_program_sources(program: &Program) -> Result<()> {
    let mut seen = std::collections::HashSet::new();
    for source in &program.sources {
        if source.locator.trim().is_empty() {
            return Err(anyhow!("source `{}` has empty locator", source.alias));
        }
        if !seen.insert(source.alias.as_str()) {
            return Err(anyhow!("duplicate source alias `{}`", source.alias));
        }
    }
    Ok(())
}

fn parse_source_decl(input: &str) -> Result<(SourceDecl, &str)> {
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

fn parse_fact_block(input: &str) -> Result<(FactDecl, &str)> {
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

fn parse_fact_row(line: &str) -> Result<Row> {
    if let Some(rest) = line.strip_prefix("flag ->") {
        return Ok(Row { flag: Some(parse_flag(rest.trim())?), ..Row::default() });
    }

    if line.starts_with("+[") {
        return Ok(Row { gazetteer: Some(parse_gazetteer(line)?), ..Row::default() });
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
        ident_parser()
            .then_ignore(end())
            .parse(key)
            .into_result()
            .map_err(|_| anyhow!("invalid assignment key `{key}`"))?;
        return Ok(Row {
            assignment: Some(Assignment { key: key.into(), value: parse_value(value)? }),
            ..Row::default()
        });
    }

    Err(anyhow!("unrecognized fact row `{line}`"))
}

fn parse_flag(input: &str) -> Result<Flag> {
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
    Ok(Flag { field: field.into(), predicate: Predicate::raw(predicate) })
}

fn parse_gazetteer(line: &str) -> Result<Gazetteer> {
    let close = matching_bracket(line, '[', ']').ok_or_else(|| anyhow!("bad gazetteer row `{line}`"))?;
    let inner = &line[2..close];
    let mut parts = inner.rsplitn(2, ',');
    let confidence = parts.next().unwrap_or_default().trim().parse::<f32>()?;
    let path = parts.next().unwrap_or_default().trim().trim_matches('"').to_string();
    if path.is_empty() {
        return Err(anyhow!("gazetteer row missing path `{line}`"));
    }
    Ok(Gazetteer { path, confidence })
}

fn parse_value_inner(raw: &str) -> Result<ValueExpr> {
    if raw.is_empty() {
        return Err(anyhow!("empty value expression"));
    }

    if raw.starts_with('[') {
        let close = matching_bracket(raw, '[', ']').ok_or_else(|| anyhow!("bad array expression `{raw}`"))?;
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

fn validate_fact_name(name: &str) -> Result<()> {
    if name.is_empty() {
        return Err(anyhow!("fact missing name"));
    }
    if !name
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.' || c == '-')
    {
        return Err(anyhow!("invalid fact name `{name}`"));
    }
    Ok(())
}

fn ident_parser<'src>() -> impl Parser<'src, &'src str, &'src str, extra::Err<Rich<'src, char>>> + Clone {
    text::ident().padded()
}

fn string_lit_parser<'src>() -> impl Parser<'src, &'src str, String, extra::Err<Rich<'src, char>>> + Clone {
    none_of('"')
        .repeated()
        .collect::<String>()
        .delimited_by(just('"'), just('"'))
        .padded()
}

fn path_parser<'src>() -> impl Parser<'src, &'src str, Vec<String>, extra::Err<Rich<'src, char>>> + Clone {
    ident_parser()
        .separated_by(just('.'))
        .at_least(1)
        .collect::<Vec<_>>()
        .map(|xs| xs.into_iter().map(str::to_string).collect::<Vec<_>>())
        .padded()
}

fn field_ref_parser<'src>() -> impl Parser<'src, &'src str, FieldRef, extra::Err<Rich<'src, char>>> + Clone {
    let dollar = just('$')
        .ignore_then(ident_parser())
        .then(ident_parser().delimited_by(just('{'), just('}')))
        .map(|(source, field)| FieldRef::new(source, field, format!("${}{{{}}}", source, field)));

    let at = just('@')
        .ignore_then(ident_parser())
        .then(ident_parser().delimited_by(just('('), just(')')))
        .map(|(source, field)| FieldRef::new(source, field, format!("@{}({})", source, field)));

    dollar.or(at).then_ignore(end())
}

fn field_value_parser<'src>() -> impl Parser<'src, &'src str, ValueExpr, extra::Err<Rich<'src, char>>> + Clone {
    let dollar = just('$')
        .ignore_then(ident_parser())
        .then(ident_parser().delimited_by(just('{'), just('}')))
        .map(|(source, field)| ValueExpr::field(source, field, format!("${}{{{}}}", source, field)));

    let at = just('@')
        .ignore_then(ident_parser())
        .then(ident_parser().delimited_by(just('('), just(')')))
        .map(|(source, field)| ValueExpr::field(source, field, format!("@{}({})", source, field)));

    dollar.or(at).then_ignore(end())
}

fn typed_field_parser<'src>() -> impl Parser<'src, &'src str, ValueExpr, extra::Err<Rich<'src, char>>> + Clone {
    let dollar = just('$')
        .ignore_then(ident_parser())
        .then(
            ident_parser()
                .then_ignore(just(',').padded())
                .then(string_lit_parser())
                .delimited_by(just('{'), just('}')),
        )
        .map(|(source, (field, type_name))| {
            ValueExpr::typed_field(
                source,
                field,
                type_name.clone(),
                format!("${}{{{}, \"{}\"}}", source, field, type_name),
            )
        });

    let at = just('@')
        .ignore_then(ident_parser())
        .then(
            ident_parser()
                .then_ignore(just(',').padded())
                .then(string_lit_parser())
                .delimited_by(just('('), just(')')),
        )
        .map(|(source, (field, type_name))| {
            ValueExpr::typed_field(
                source,
                field,
                type_name.clone(),
                format!("@{}({}, \"{}\")", source, field, type_name),
            )
        });

    dollar.or(at).then_ignore(end())
}

fn source_ref_parser<'src>() -> impl Parser<'src, &'src str, ValueExpr, extra::Err<Rich<'src, char>>> + Clone {
    let dollar = just('$')
        .ignore_then(ident_parser())
        .map(|source| ValueExpr::source_ref(source, format!("${}", source)));
    let at = just('@')
        .ignore_then(ident_parser())
        .map(|source| ValueExpr::source_ref(source, format!("@{}", source)));
    dollar.or(at).then_ignore(end())
}

fn source_call_parser<'src>() -> impl Parser<'src, &'src str, ValueExpr, extra::Err<Rich<'src, char>>> + Clone {
    just('~')
        .ignore_then(ident_parser())
        .then(path_parser().delimited_by(just('('), just(')')))
        .then_ignore(end())
        .map(|(source, path)| {
            let path_s = path.join(".");
            ValueExpr::call(source, path, format!("~{}({})", source, path_s))
        })
}

fn classify_call_parser<'src>() -> impl Parser<'src, &'src str, ValueExpr, extra::Err<Rich<'src, char>>> + Clone {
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

fn split_top_level_commas(input: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut start = 0usize;
    let mut paren = 0usize;
    let mut bracket = 0usize;
    let mut in_str = false;
    let mut prev = '\0';

    for (i, ch) in input.char_indices() {
        if ch == '"' && prev != '\\' {
            in_str = !in_str;
        }
        if !in_str {
            match ch {
                '(' => paren += 1,
                ')' => paren = paren.saturating_sub(1),
                '[' => bracket += 1,
                ']' => bracket = bracket.saturating_sub(1),
                ',' if paren == 0 && bracket == 0 => {
                    out.push(input[start..i].trim());
                    start = i + 1;
                }
                _ => {}
            }
        }
        prev = ch;
    }
    out.push(input[start..].trim());
    out
}

fn strip_comments(input: &str) -> String {
    input
        .lines()
        .map(|line| {
            let mut in_str = false;
            let mut prev = '\0';
            for (i, ch) in line.char_indices() {
                if ch == '"' && prev != '\\' {
                    in_str = !in_str;
                }
                if ch == '#' && !in_str && !line[i..].starts_with("#{") {
                    return line[..i].to_string();
                }
                prev = ch;
            }
            line.to_string()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn matching_brace(input: &str) -> Option<usize> {
    matching_bracket(input, '{', '}')
}

fn matching_bracket(input: &str, open: char, close: char) -> Option<usize> {
    let mut depth = 0usize;
    let mut in_str = false;
    let mut prev = '\0';
    for (i, ch) in input.char_indices() {
        if ch == '"' && prev != '\\' {
            in_str = !in_str;
        }
        if !in_str {
            if ch == open {
                depth += 1;
            }
            if ch == close {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return Some(i);
                }
            }
        }
        prev = ch;
    }
    None
}

fn format_errors<E: core::fmt::Debug>(errs: Vec<E>) -> String {
    errs.into_iter().map(|e| format!("{e:?}")).collect::<Vec<_>>().join("; ")
}

fn preview(s: &str) -> String {
    let mut out = s.chars().take(80).collect::<String>();
    if s.len() > out.len() {
        out.push('…');
    }
    out.replace('\n', "\\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_meaningful_values() {
        let field = parse_value("$f1{value}").unwrap();
        assert_eq!(field.kind, "field");
        assert_eq!(field.source.as_deref(), Some("f1"));
        assert_eq!(field.field.as_deref(), Some("value"));

        let typed = parse_value("$f3{tlabel, \"financial_concept\"}").unwrap();
        assert_eq!(typed.kind, "typed");
        assert_eq!(typed.type_name.as_deref(), Some("financial_concept"));

        let stance = parse_value("~w1(classify.stance -> [\"favorable\", \"critical\"])").unwrap();
        assert_eq!(stance.kind, "classify");
        assert_eq!(stance.path, vec!["classify", "stance"]);
        assert_eq!(stance.labels, vec!["favorable", "critical"]);
    }

    #[test]
    fn parses_thin_program() {
        let src = r#"
            #{f1}[sec_2025q{.}_num]
            #{f2}[sec_2025q{.}_sub]
            ~{w1}[https://efts.sec.gov/LATEST/search-index?q={subject.cik}]

            fact measurement.sec_reported {
                subject: company $f2{cik}
                object: $f1{tag, "financial_concept"}
                mentions: ~w1(ner.org)
                stance: ~w1(classify.stance -> ["favorable", "critical", "neutral"])
                provenance: [$f1, $f2]
                $f1{adsh} == $f2{adsh}
                flag -> value_number ^[0-9]{12,}
                +[./gazetteers/sec_companies.txt, 0.9]
            }
        "#;

        let p = parse_program(src).unwrap();
        assert_eq!(p.sources.len(), 3);
        assert_eq!(p.facts.len(), 1);
        assert_eq!(p.facts[0].assignments().count(), 5);
        assert_eq!(p.facts[0].joins().count(), 1);
        assert_eq!(p.facts[0].flags().count(), 1);
        assert_eq!(p.facts[0].gazetteers().count(), 1);

        let object = p.facts[0].assignments().find(|a| a.key == "object").unwrap();
        assert_eq!(object.value.kind, "typed");
    }
}
