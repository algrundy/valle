use std::{error::Error, fmt};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceLocation {
    pub offset: usize,
    pub line: usize,
    pub column: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompileError {
    pub message: String,
    pub location: SourceLocation,
}

impl CompileError {
    pub(crate) fn new(message: impl Into<String>, source: &str, offset: usize) -> Self {
        let prefix = source.get(..offset).unwrap_or(source);
        let line = prefix.bytes().filter(|byte| *byte == b'\n').count() + 1;
        let column = prefix
            .rsplit_once('\n')
            .map_or(prefix.len() + 1, |(_, tail)| tail.len() + 1);
        Self {
            message: message.into(),
            location: SourceLocation {
                offset,
                line,
                column,
            },
        }
    }
}

impl SourceLocation {
    pub(crate) fn at(source: &str, offset: usize) -> Self {
        CompileError::new("", source, offset).location
    }
}

impl fmt::Display for CompileError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "{} at {}:{}",
            self.message, self.location.line, self.location.column
        )
    }
}

impl Error for CompileError {}
