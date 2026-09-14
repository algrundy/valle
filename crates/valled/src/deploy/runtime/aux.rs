use std::sync::Arc;

use crate::deploy::runtime::{K3sActuator, K3sRuntimeConfig, RuntimeActuator};

/// The actuator for one-shot control commands (`undeploy`).
///
/// Identical to the reconciliation actuator: there is no reduced "control
/// only" runtime, and no silent fallback to a runtime that starts nothing.
pub async fn control_actuator() -> anyhow::Result<Arc<dyn RuntimeActuator>> {
    reconciliation_actuator().await
}

pub async fn reconciliation_actuator() -> anyhow::Result<Arc<dyn RuntimeActuator>> {
    Ok(Arc::new(
        K3sActuator::connect(K3sRuntimeConfig::from_environment()?).await?,
    ))
}
