//! Runtime actuation for published Valle deployment plans.
//!
//! Planning produces immutable plans; an actuator performs the small set of
//! runtime-independent side effects needed to make, converge, and remove
//! those plans. There is one production runtime: k3s.

mod aux;
pub mod k3s;
mod proto;
pub mod topology;
mod traits;

pub use aux::{control_actuator, reconciliation_actuator};
pub use k3s::{K3sActuator, K3sRuntimeConfig};
pub use proto::{
    DrainStatus, RunnerDrainStatus, RunnerHealth, RunnerInstance, RunnerObservation,
    RunnerObservationStatus, RunnerOutcome, RunnerTarget, RuntimeCleanup,
};
pub use topology::{
    AUDIT_STREAM, COMMANDS_STREAM, DEAD_LETTER_STREAM, RUNS_STREAM, RuntimeTopology,
};
pub use traits::RuntimeActuator;
