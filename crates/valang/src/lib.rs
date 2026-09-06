//! Compiler for the small, component-oriented Virlang language.

pub mod compiler;
pub mod error;
pub mod graph;
pub mod manifest;
pub mod query;

mod parser;
mod validate;
mod value;

pub use compiler::{AuthorPlane, CompileOptions, LanguageProfile, compile};
pub use error::{CompileError, SourceLocation};
pub use graph::{
    GraphEdge, GraphError, GraphNode, MissingSystem, NodeKind, ResourceNode, ResourceWriter,
    WorldGraph, collapsed_resource_ids, derive_world_graph,
};
pub use manifest::*;
pub use query::FrontendQueryContract;
