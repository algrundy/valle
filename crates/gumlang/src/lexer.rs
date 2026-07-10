use crate::{ParseError, Span};

#[derive(Debug, Clone, PartialEq)]
pub struct Token {
    pub kind: TokenKind,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub enum TokenKind {
    Ident(String),
    String(String),
    Number(String),
    Hash,
    Tilde,
    At,
    Plus,
    Dollar,
    LBrace,
    RBrace,
    LBracket,
    RBracket,
    LParen,
    RParen,
    Colon,
    Comma,
    Pipe,
    Parallel,
    Arrow,
    EqEq,
    Operator(String),
}

pub fn lex(input: &str) -> Result<Vec<Token>, ParseError> {
    let bytes = input.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;

    while i < bytes.len() {
        match bytes[i] {
            b' ' | b'\t' | b'\r' | b'\n' => i += 1,
            b'/' if bytes.get(i + 1) == Some(&b'/') => {
                i += 2;
                while i < bytes.len() && bytes[i] != b'\n' { i += 1; }
            }
            b'"' => {
                let start = i;
                i += 1;
                let mut value = String::new();
                let mut closed = false;
                while i < bytes.len() {
                    match bytes[i] {
                        b'"' => { i += 1; closed = true; break; }
                        b'\\' => {
                            i += 1;
                            let Some(&escaped) = bytes.get(i) else {
                                return Err(ParseError::new("unterminated escape", Span::new(start, i)));
                            };
                            value.push(match escaped { b'n' => '\n', b'r' => '\r', b't' => '\t', b'"' => '"', b'\\' => '\\', other => other as char });
                            i += 1;
                        }
                        byte => { value.push(byte as char); i += 1; }
                    }
                }
                if !closed { return Err(ParseError::new("unterminated string", Span::new(start, i))); }
                out.push(Token { kind: TokenKind::String(value), span: Span::new(start, i) });
            }
            b'#' => push(&mut out, TokenKind::Hash, i, { i += 1; i }),
            b'~' => push(&mut out, TokenKind::Tilde, i, { i += 1; i }),
            b'@' => push(&mut out, TokenKind::At, i, { i += 1; i }),
            b'+' => push(&mut out, TokenKind::Plus, i, { i += 1; i }),
            b'$' => push(&mut out, TokenKind::Dollar, i, { i += 1; i }),
            b'{' => push(&mut out, TokenKind::LBrace, i, { i += 1; i }),
            b'}' => push(&mut out, TokenKind::RBrace, i, { i += 1; i }),
            b'[' => push(&mut out, TokenKind::LBracket, i, { i += 1; i }),
            b']' => push(&mut out, TokenKind::RBracket, i, { i += 1; i }),
            b'(' => push(&mut out, TokenKind::LParen, i, { i += 1; i }),
            b')' => push(&mut out, TokenKind::RParen, i, { i += 1; i }),
            b':' => push(&mut out, TokenKind::Colon, i, { i += 1; i }),
            b',' => push(&mut out, TokenKind::Comma, i, { i += 1; i }),
            b'|' => push(&mut out, TokenKind::Pipe, i, { i += 1; i }),
            b'<' if bytes.get(i + 1) == Some(&b'>') => push(&mut out, TokenKind::Parallel, i, { i += 2; i }),
            b'-' if bytes.get(i + 1) == Some(&b'>') => push(&mut out, TokenKind::Arrow, i, { i += 2; i }),
            b'=' if bytes.get(i + 1) == Some(&b'=') => push(&mut out, TokenKind::EqEq, i, { i += 2; i }),
            b'!' | b'<' | b'>' | b'=' | b'^' => {
                let start = i;
                i += 1;
                while i < bytes.len() && matches!(bytes[i], b'=' | b'~') { i += 1; }
                out.push(Token { kind: TokenKind::Operator(input[start..i].to_string()), span: Span::new(start, i) });
            }
            b'0'..=b'9' => {
                let start = i;
                i += 1;
                while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || matches!(bytes[i], b'.' | b'_' | b'-')) { i += 1; }
                out.push(Token { kind: TokenKind::Number(input[start..i].to_string()), span: Span::new(start, i) });
            }
            byte if is_ident_start(byte) => {
                let start = i;
                i += 1;
                while i < bytes.len() && is_ident_continue(bytes[i]) { i += 1; }
                out.push(Token { kind: TokenKind::Ident(input[start..i].to_string()), span: Span::new(start, i) });
            }
            other => {
                return Err(ParseError::new(format!("unexpected character `{}`", other as char), Span::new(i, i + 1)));
            }
        }
    }

    Ok(out)
}

fn push(out: &mut Vec<Token>, kind: TokenKind, start: usize, end: usize) {
    out.push(Token { kind, span: Span::new(start, end) });
}

fn is_ident_start(byte: u8) -> bool {
    byte.is_ascii_alphabetic() || matches!(byte, b'_' | b'.' | b'/')
}

fn is_ident_continue(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.' | b'/' | b'-' | b'%' | b'*' | b'?')
}
