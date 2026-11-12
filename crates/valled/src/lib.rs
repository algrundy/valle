//! Admission, deployment and scheduling authority for Valle.
//!
//! Read `daemon` for submitted-source compilation and activation, `deploy` for
//! pinned planning/k3s operations, and `service::ControlPlane` for scheduling
//! work against an already active plan. `transport` relays durable outbox rows
//! and consumes runtime events. Scheduling acceptance is distinct from job
//! completion. Repository `docs/code-map.md` links the complete flow and tests.

pub mod cli;
pub mod daemon;
pub mod data;
pub mod deploy;
pub mod missions;
pub mod proto;
pub mod service;
pub mod transport;

#[cfg(test)]
mod tests;
