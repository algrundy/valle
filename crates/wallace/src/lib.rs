//! Agent-neutral MCP adapter over Valle's existing APIs.
//!
//! OpenClaw owns inference and conversations. VAPI owns its capability catalog;
//! core owns predicates/facts and their eventual access policy. This crate
//! presents supported reads without inventing semantic definitions or exposing
//! the fixture-backed query endpoint as a real knowledge store.

pub mod config;
pub mod mcp;
mod vapi;

#[doc(hidden)]
#[allow(clippy::doc_lazy_continuation)] // Comments are generated from the canonical VAPI proto.
pub mod proto {
    tonic::include_proto!("valle.v1");
}

pub use config::Config;
pub use mcp::ValleMcp;
