use crate::parse::syn::ident_parser;
use chumsky::prelude::*;

pub fn split_top_level_commas(input: &str) -> Vec<&str> {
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

pub fn strip_comments(input: &str) -> String {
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

pub fn matching_brace(input: &str) -> Option<usize> {
    matching_bracket(input, '{', '}')
}

pub fn matching_bracket(input: &str, open: char, close: char) -> Option<usize> {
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

pub fn format_errors<E: core::fmt::Debug>(errs: Vec<E>) -> String {
    errs.into_iter()
        .map(|e| format!("{e:?}"))
        .collect::<Vec<_>>()
        .join("; ")
}

pub fn preview(s: &str) -> String {
    let mut out = s.chars().take(80).collect::<String>();
    if s.len() > out.len() {
        out.push('…');
    }
    out.replace('\n', "\\n")
}

pub fn path_parser<'src>(
) -> impl Parser<'src, &'src str, Vec<String>, extra::Err<Rich<'src, char>>> + Clone {
    ident_parser()
        .separated_by(just('.'))
        .at_least(1)
        .collect::<Vec<_>>()
        .map(|xs| xs.into_iter().map(str::to_string).collect::<Vec<_>>())
        .padded()
}
