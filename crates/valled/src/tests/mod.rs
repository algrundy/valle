//! In-crate behavior tests. Only the modules that compile against the
//! current (schema v5) grammar and library APIs are wired in here.

mod daemon_test;
mod k3s_test;
mod mission_test;
mod reconcile_test;
mod runtime_events_test;
mod schedule_idempotency_test;
mod staged_activation_test;
mod submission_test;
mod systems_test;
mod routed_admission_test;
mod transform_catalog_test;
