//! `vspace` owns the single shared operation both VAPI and Valled need:
//! given a compiled [`valang::ValangManifest`] and one selected
//! [`valang::WorldManifest`], derive a deterministic world graph of the
//! world's bound systems, the blueprints/facts they read and write, and the
//! directed access edges between them.
//!
//! The crate is pure data: no protobuf, no database, no async runtime.
//! Consumers convert [`WorldGraph`] into their own transport or deployment
//! types; see [`graph`] for the exact derivation rules.

pub mod graph;

pub use graph::{
    GraphEdge, GraphError, GraphNode, MissingSystem, NodeKind, ResourceNode, ResourceWriter,
    WorldGraph, collapsed_resource_ids, derive_world_graph,
};
