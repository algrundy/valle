pub mod ast;
pub mod error;
pub mod ir;
pub mod parser;

pub use ast::*;
pub use error::{ParseError, Span};
pub use ir::*;
pub use parser::parse_file;

/// Parse Gumlang source and lower it into the stable compiler IR.
pub fn compile_frontend(source: &str) -> Result<ProgramIr, ParseError> {
    lower_file(parse_file(source)?)
}
