//! Virlang compiles bounded declarations of intent into immutable manifests.
//! It does not execute flows, access storage, hold credentials, or schedule work.

mod compiler;
mod error;
mod manifest;
mod parser;

pub use compiler::{AuthorPlane, CompileOptions, LanguageProfile, compile};
pub use error::{CompileError, SourceLocation};
pub use manifest::*;
pub use parser::{ParsedDeclaration, ParsedProgram, parse};
