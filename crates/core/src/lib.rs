//! Shared contracts and execution mechanisms for Virgil.
//!
//! This crate does not schedule work, expose an API, or implement a Vact
//! component. Those responsibilities belong to `virgild`, `vapi`, and the
//! external Vact repository respectively.

pub mod artifacts;
pub mod audit;
pub mod cache;
pub mod components;
pub mod context;
pub mod jobs;
pub mod objects;
pub mod plans;
pub mod policy;
pub mod runtime;
pub mod transport;
