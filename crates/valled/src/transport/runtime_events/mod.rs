//! Event-driven runtime status: the durable NATS JetStream consumer that
//! replaces periodic `reconcile_runtime` polling during normal daemon
//! operation.
//!
//! See module docs on [`consumer::RuntimeEventConsumer`],
//! [`topology::ensure_runtime_events_topology`], and
//! [`deadlines::DeadlineMonitor`] for the pieces; [`crate::daemon`] wires
//! them together.

pub mod consumer;
pub mod dead_letter;
pub mod deadlines;
pub mod topology;

pub use consumer::RuntimeEventConsumer;
pub use deadlines::{DeadlineMonitor, InstanceKey};
pub use topology::{RuntimeEventsConfig, ensure_runtime_events_topology};
