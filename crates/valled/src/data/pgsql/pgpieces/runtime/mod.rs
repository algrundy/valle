//! Persistence for runtime deployments, workers, instances, and status events.

pub mod aux;
pub mod drain;
pub mod event;
pub mod outcome;
pub mod proto;
pub mod reconcile;
pub mod undeploy;

#[cfg(test)]
mod tests;

pub use proto::*;
