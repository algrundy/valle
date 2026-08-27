//! Compiler for the small, component-oriented Virlang language.

pub mod compiler;
pub mod error;
pub mod manifest;

mod parser;
mod validate;

pub use compiler::{AuthorPlane, CompileOptions, LanguageProfile, compile};
pub use error::{CompileError, SourceLocation};
pub use manifest::*;
