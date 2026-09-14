//! The k3s runtime: Valled's only production runtime path.
//!
//! Valled declares one Kubernetes Deployment per runner and converges it.
//! Kubernetes owns the pods underneath, so nothing here manages, signals, or
//! replaces an individual replica.

mod actuate;
mod client;
mod config;
mod observe;

pub use actuate::K3sActuator;
pub use client::{CommandOutput, KubectlProcessRunner, KubernetesCommandRunner};
pub use config::K3sRuntimeConfig;

#[cfg(test)]
mod tests;
