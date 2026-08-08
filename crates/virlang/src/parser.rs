use std::collections::BTreeMap;

use crate::{CompileError, SourceLocation};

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
    let mut cursor = 0;
    let mut declarations = Vec::new();
    while let Some(start) = next_content(source, cursor) {
        let (kind, after_kind) = word(source, start)?;
        let (name_start, _) = next_token(source, after_kind)
            .ok_or_else(|| CompileError::new("missing declaration name", source, after_kind))?;
        let (name, after_name) = word(source, name_start)?;
        let brace = next_content(source, after_name)
            .ok_or_else(|| CompileError::new("missing declaration body", source, after_name))?;
        if source.as_bytes().get(brace) != Some(&b'{') {
            return Err(CompileError::new(
                "expected `{` after declaration name",
                source,
                brace,
            ));
        }
        let end = matching_brace(source, brace)?;
        let body = source
            .get(brace + 1..end)
            .ok_or_else(|| CompileError::new("invalid declaration body", source, brace))?;
        declarations.push(ParsedDeclaration {
            kind: kind.to_owned(),
            name: name.to_owned(),
            fields: parse_fields(body, source, brace + 1)?,
            location: CompileError::new("", source, start).location,
        });
        cursor = end + 1;
    }
    Ok(ParsedProgram { declarations })
}

fn parse_fields(
    body: &str,
    source: &str,
    base: usize,
) -> Result<BTreeMap<String, String>, CompileError> {
    let mut fields = BTreeMap::new();
    let mut offset = 0;
    while let Some(start) = next_content(body, offset) {
        let line_end = statement_end(body, start)?;
        let statement = body
            .get(start..line_end)
            .ok_or_else(|| CompileError::new("invalid field", source, base + start))?
            .trim();
        if statement.is_empty() {
            offset = line_end.saturating_add(1);
            continue;
        }
        let (key, value) = statement.split_once(':').ok_or_else(|| {
            CompileError::new("fields must use `name: value`", source, base + start)
        })?;
        let key = key.trim();
        let value = value.trim().trim_end_matches(',').trim();
        if key.is_empty() || value.is_empty() {
            return Err(CompileError::new(
                "field name and value cannot be empty",
                source,
                base + start,
            ));
        }
        if fields.insert(key.to_owned(), value.to_owned()).is_some() {
            return Err(CompileError::new(
                format!("duplicate field `{key}`"),
                source,
                base + start,
            ));
        }
        offset = line_end.saturating_add(1);
    }
    Ok(fields)
}

fn statement_end(source: &str, start: usize) -> Result<usize, CompileError> {
    let mut square = 0usize;
    let mut curly = 0usize;
    let mut quoted = false;
    let mut escaped = false;
    for (relative, ch) in source.get(start..).unwrap_or_default().char_indices() {
        if quoted {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                quoted = false;
            }
            continue;
        }
        match ch {
            '"' => quoted = true,
            '[' => square += 1,
            ']' => {
                square = square
                    .checked_sub(1)
                    .ok_or_else(|| CompileError::new("unmatched `]`", source, start + relative))?
            }
            '{' => curly += 1,
            '}' => {
                curly = curly
                    .checked_sub(1)
                    .ok_or_else(|| CompileError::new("unmatched `}`", source, start + relative))?
            }
            '\n' if square == 0 && curly == 0 => return Ok(start + relative),
            _ => {}
        }
    }
    if quoted || square != 0 || curly != 0 {
        return Err(CompileError::new("unterminated field value", source, start));
    }
    Ok(source.len())
}

fn matching_brace(source: &str, open: usize) -> Result<usize, CompileError> {
    let mut depth = 0usize;
    let mut quoted = false;
    let mut escaped = false;
    for (relative, ch) in source.get(open..).unwrap_or_default().char_indices() {
        let offset = open + relative;
        if quoted {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                quoted = false;
            }
            continue;
        }
        match ch {
            '"' => quoted = true,
            '{' => depth += 1,
            '}' => {
                depth = depth
                    .checked_sub(1)
                    .ok_or_else(|| CompileError::new("unmatched `}`", source, offset))?;
                if depth == 0 {
                    return Ok(offset);
                }
            }
            _ => {}
        }
    }
    Err(CompileError::new("unclosed declaration body", source, open))
}

fn next_content(source: &str, mut cursor: usize) -> Option<usize> {
    let bytes = source.as_bytes();
    while cursor < bytes.len() {
        if bytes[cursor].is_ascii_whitespace() {
            cursor += 1;
            continue;
        }
        if bytes.get(cursor..cursor + 2) == Some(b"//") {
            cursor = source
                .get(cursor..)?
                .find('\n')
                .map_or(bytes.len(), |relative| cursor + relative + 1);
            continue;
        }
        return Some(cursor);
    }
    None
}

fn next_token(source: &str, cursor: usize) -> Option<(usize, usize)> {
    let start = next_content(source, cursor)?;
    Some((start, start))
}

fn word(source: &str, start: usize) -> Result<(&str, usize), CompileError> {
    let end = source
        .get(start..)
        .unwrap_or_default()
        .find(|ch: char| ch.is_whitespace() || ch == '{')
        .map_or(source.len(), |relative| start + relative);
    if end == start {
        return Err(CompileError::new("expected identifier", source, start));
    }
    let value = source
        .get(start..end)
        .ok_or_else(|| CompileError::new("invalid identifier", source, start))?;
    if !value
        .chars()
        .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-' | '.'))
    {
        return Err(CompileError::new(
            format!("invalid identifier `{value}`"),
            source,
            start,
        ));
    }
    Ok((value, end))
}
