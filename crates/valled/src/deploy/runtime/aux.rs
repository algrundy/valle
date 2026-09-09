use std::sync::Arc;

use crate::deploy::runtime::{
    PlanOnlyActuator, RuntimeActuator,
    docker::{DockerActuator, DockerRuntimeConfig},
};

pub async fn control_actuator() -> anyhow::Result<Arc<dyn RuntimeActuator>> {
    match runtime()? {
        RuntimeSelection::Docker => Ok(Arc::new(DockerActuator::control_connect().await?)),
        RuntimeSelection::PlanOnly => Ok(Arc::new(PlanOnlyActuator)),
    }
}

pub async fn reconciliation_actuator() -> anyhow::Result<Arc<dyn RuntimeActuator>> {
    match runtime()? {
        RuntimeSelection::Docker => Ok(Arc::new(
            DockerActuator::connect(DockerRuntimeConfig::from_environment()?).await?,
        )),
        RuntimeSelection::PlanOnly => Ok(Arc::new(PlanOnlyActuator)),
    }
}

enum RuntimeSelection {
    Docker,
    PlanOnly,
}

fn runtime() -> anyhow::Result<RuntimeSelection> {
    match std::env::var("VALLE_RUNTIME")
        .unwrap_or_else(|_| "docker".into())
        .as_str()
    {
        "docker" => Ok(RuntimeSelection::Docker),
        "plan-only" | "none" => Ok(RuntimeSelection::PlanOnly),
        value => anyhow::bail!("unknown VALLE_RUNTIME `{value}`; expected `docker` or `plan-only`"),
    }
}
