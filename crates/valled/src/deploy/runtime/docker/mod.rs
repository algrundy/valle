//! Local Docker implementation of runtime actuation.

mod actuate;
mod aux;
mod config;
mod env;
mod proto;

pub use actuate::DockerActuator;
pub use aux::container_name;
pub use config::DockerRuntimeConfig;
pub use proto::{AUDIT_STREAM, COMMANDS_STREAM, DEAD_LETTER_STREAM, RUNS_STREAM};

#[cfg(test)]
mod tests;
