//! Runtime actuation for published Valle deployment plans.
//!
//! Planning produces immutable plans; an actuator performs the small set of
//! runtime-independent side effects needed to make or remove those plans.

mod aux;
pub mod docker;
mod plan;
mod proto;
mod traits;

pub use aux::{control_actuator, reconciliation_actuator};
pub use plan::PlanOnlyActuator;
pub use proto::{
    DrainStatus, ExpectedInstance, InstanceProbe, RunnerDrainStatus, RunnerHealth, RunnerInstance,
    RunnerOutcome, RuntimeCleanup,
};
pub use traits::RuntimeActuator;
