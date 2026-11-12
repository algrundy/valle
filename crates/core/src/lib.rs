//! Shared contracts and execution mechanisms for valle.
//!
//! This crate does not schedule work, expose an API, or implement a Vact
//! component. Those responsibilities belong to `valled`, `vapi`, and the
//! external Vact repository respectively.

pub mod artifacts;
pub mod audit;
pub mod cancellation;
pub mod components;
pub mod config_schema;
pub mod context;
#[path = "ecs.rs"]
pub mod world;
// Source-compatible bridge for callers using the earlier implementation term.
#[doc(hidden)]
pub use world as ecs;
pub mod fact_blueprints;
pub mod label_mappings;
pub mod facts;
pub mod jobs;
pub mod objects;
pub mod packs;
pub mod plans;
pub mod policy;
pub mod releases;
pub mod runtime;
pub mod runtime_status;
pub mod security;
pub mod services;
pub mod transport;
pub mod workflow;
