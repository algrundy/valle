//! Shared contracts and execution mechanisms for valle.
//!
//! This crate does not schedule work, expose an API, or implement a Vact
//! component. Those responsibilities belong to `valled`, `vapi`, and the
//! external Vact repository respectively.

pub mod artifacts;
pub mod audit;
pub mod components;
pub mod context;
pub mod ecs;
pub mod jobs;
pub mod objects;
pub mod plans;
pub mod policy;
pub mod releases;
pub mod runtime;
pub mod transport;
pub mod graph;



pub use graph::{
    GraphEdge, GraphError, GraphNode, MissingSystem, NodeKind, ResourceNode, ResourceWriter,
    WorldGraph, collapsed_resource_ids, derive_world_graph,
};
