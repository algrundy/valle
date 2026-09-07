//! The runtime-actuator seam.
//!
//! [`crate::deploy::actuate::Deployer`] is named like an actuator but is only
//! a *planner and publisher*: it lowers Valang into immutable runner plans and
//! puts them in MinIO. Nothing in it ever made a process exist. This module is
//! the missing half — the narrow interface between "a plan is published" and
//! "something is running that plan" — with a local Docker implementation in
//! [`docker`] and room for Kubernetes to slot in behind the same trait later.
//!
//! The split matters for a reason beyond tidiness: publishing a plan is
//! idempotent and side-effect-free, while actuation creates processes that
//! outlive the call. Keeping them apart means a planning failure never leaves
//! containers behind, and an actuation failure never corrupts a published plan.

pub mod docker;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::proto::deploy::DeploymentPlan;

/// Summary of resources removed during deployment cleanup.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuntimeCleanup {
    pub instances_removed: Vec<String>,
    pub consumers_removed: Vec<String>,
}

/// What probing one running instance returned.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub enum InstanceProbe {
    Healthy {
        instance_id: String,
        instance_name: String,
    },
    Pending {
        instance_id: String,
        instance_name: String,
    },
    Failed {
        instance_name: String,
        reason: String,
    },
}

/// One running process created for a runner.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RunnerInstance {
    pub replica: u32,
    pub instance_id: String,
    pub instance_name: String,
}

/// The runtime identity Valled expects for one replica.
///
/// Actuators must verify this metadata rather than trusting a deterministic
/// process name. A stale or unrelated process with the same name is not an
/// instance of this deployment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExpectedInstance {
    pub deployment_id: Uuid,
    pub world_id: String,
    pub runner_id: String,
    pub replica: u32,
    pub plan_digest: Option<String>,
}

/// Whether a runner's processes came up.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum RunnerHealth {
    Healthy,
    Failed { reason: String },
}

impl RunnerHealth {
    pub fn failed(reason: impl Into<String>) -> Self {
        Self::Failed {
            reason: reason.into(),
        }
    }

    /// The `deployment_workers.status` value this maps to.
    pub fn status(&self) -> &'static str {
        match self {
            Self::Healthy => "healthy",
            Self::Failed { .. } => "failed",
        }
    }

    pub fn reason(&self) -> Option<&str> {
        match self {
            Self::Healthy => None,
            Self::Failed { reason } => Some(reason),
        }
    }
}

/// What actuating one runner produced.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RunnerOutcome {
    pub runner_id: String,
    pub health: RunnerHealth,
    pub instances: Vec<RunnerInstance>,
}

/// Makes a published deployment plan real.
///
/// Implementations must be idempotent for the same deployment: re-applying a
/// deployment replaces its own processes rather than accumulating them, so a
/// retried submission converges instead of multiplying workers.
#[async_trait]
pub trait RuntimeActuator: Send + Sync {
    /// Short identifier recorded alongside runtime rows (`docker`, `k8s`, ...).
    fn kind(&self) -> &'static str;

    /// Create the messaging topology the plan's transports refer to.
    ///
    /// This must run before any worker starts: `vworker` *looks up* its
    /// stream and durable consumer and exits if they are absent, and every
    /// publish it makes (results, audit, dead letters) is a JetStream publish
    /// that waits for an ack, so an uncovered subject fails every job.
    async fn ensure_topology(&self, deployment: &DeploymentPlan) -> anyhow::Result<()>;

    /// Start (or converge) the processes for every runner in the deployment.
    ///
    /// A per-runner failure is reported through [`RunnerOutcome`] rather than
    /// returned as an error, so one bad runner does not hide the state of the
    /// others. An `Err` here means the actuation could not be attempted at all.
    async fn apply(&self, deployment: &DeploymentPlan) -> anyhow::Result<Vec<RunnerOutcome>>;

    /// Clean up deployment-owned runtime resources (containers and NATS consumers)
    /// described by this plan.
    async fn cleanup(&self, deployment: &DeploymentPlan) -> anyhow::Result<RuntimeCleanup>;

    /// Remove everything this actuator created for one deployment (fallback for legacy rows).
    async fn stop(&self, deployment_id: Uuid) -> anyhow::Result<()>;

    /// Remove everything this actuator created for one world.
    async fn stop_world(&self, world_id: &str) -> anyhow::Result<()>;

    /// Probe one expected instance and verify that its runtime ownership
    /// metadata matches the authoritative deployment.
    async fn probe_instance(&self, expected: &ExpectedInstance) -> anyhow::Result<InstanceProbe>;

    /// Remove managed instances belonging to this deployment that are not in
    /// the authoritative expected-name set. Returns the removed names.
    async fn prune_unexpected(
        &self,
        deployment_id: Uuid,
        expected_names: &[String],
    ) -> anyhow::Result<Vec<String>>;

    /// Find and remove all managed instances whose deployment ID is not among
    /// `active_deployments` (the set of deployments desiring `running`).
    async fn sweep_orphans(
        &self,
        active_deployments: &std::collections::HashSet<Uuid>,
    ) -> anyhow::Result<Vec<String>>;

    /// Deterministic name for one runner instance in this runtime.
    fn instance_name(&self, world_id: &str, runner_id: &str, replica: u32) -> String;
}

/// Creates an actuator configured for control/inspection operations (stopping
/// worlds, probing containers, cleaning up deployment resources) without requiring
/// worker runtime launch secrets like MinIO signing keys.
pub async fn control_actuator() -> anyhow::Result<std::sync::Arc<dyn RuntimeActuator>> {
    match std::env::var("VALLE_RUNTIME")
        .unwrap_or_else(|_| "docker".into())
        .as_str()
    {
        "docker" => Ok(std::sync::Arc::new(
            docker::DockerActuator::control_connect().await?,
        )),
        "plan-only" | "none" => Ok(std::sync::Arc::new(PlanOnlyActuator)),
        value => anyhow::bail!("unknown VALLE_RUNTIME `{value}`; expected `docker` or `plan-only`"),
    }
}

/// Creates the fully configured actuator used when reconciliation may need to
/// recreate runtime instances. Unlike [`control_actuator`], this requires the
/// worker launch configuration and a live topology connection.
pub async fn reconciliation_actuator() -> anyhow::Result<std::sync::Arc<dyn RuntimeActuator>> {
    match std::env::var("VALLE_RUNTIME")
        .unwrap_or_else(|_| "docker".into())
        .as_str()
    {
        "docker" => Ok(std::sync::Arc::new(
            docker::DockerActuator::connect(docker::DockerRuntimeConfig::from_environment()?)
                .await?,
        )),
        "plan-only" | "none" => Ok(std::sync::Arc::new(PlanOnlyActuator)),
        value => anyhow::bail!("unknown VALLE_RUNTIME `{value}`; expected `docker` or `plan-only`"),
    }
}

/// An actuator that plans but never launches. This is the honest default for
/// environments that have no local runtime (CI, plan-only review), and keeps
/// "nothing was started" an explicit, recorded choice rather than a silent one.
pub struct PlanOnlyActuator;

#[async_trait]
impl RuntimeActuator for PlanOnlyActuator {
    fn kind(&self) -> &'static str {
        "plan-only"
    }

    async fn ensure_topology(&self, _deployment: &DeploymentPlan) -> anyhow::Result<()> {
        Ok(())
    }

    async fn apply(&self, deployment: &DeploymentPlan) -> anyhow::Result<Vec<RunnerOutcome>> {
        Ok(deployment
            .runners
            .iter()
            .map(|runner| RunnerOutcome {
                runner_id: runner.plan.tram_id.clone(),
                health: RunnerHealth::failed("no runtime actuator is configured"),
                instances: Vec::new(),
            })
            .collect())
    }

    async fn cleanup(&self, _deployment: &DeploymentPlan) -> anyhow::Result<RuntimeCleanup> {
        Ok(RuntimeCleanup::default())
    }

    async fn stop(&self, _deployment_id: Uuid) -> anyhow::Result<()> {
        Ok(())
    }

    async fn stop_world(&self, _world_id: &str) -> anyhow::Result<()> {
        Ok(())
    }

    async fn probe_instance(&self, expected: &ExpectedInstance) -> anyhow::Result<InstanceProbe> {
        Ok(InstanceProbe::Failed {
            instance_name: self.instance_name(
                &expected.world_id,
                &expected.runner_id,
                expected.replica,
            ),
            reason: "no runtime actuator is configured".into(),
        })
    }

    async fn prune_unexpected(
        &self,
        _deployment_id: Uuid,
        _expected_names: &[String],
    ) -> anyhow::Result<Vec<String>> {
        Ok(Vec::new())
    }

    async fn sweep_orphans(
        &self,
        _active_deployments: &std::collections::HashSet<Uuid>,
    ) -> anyhow::Result<Vec<String>> {
        Ok(Vec::new())
    }

    fn instance_name(&self, world_id: &str, runner_id: &str, replica: u32) -> String {
        docker::container_name(world_id, runner_id, replica)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn health_maps_to_recorded_status() {
        assert_eq!(RunnerHealth::Healthy.status(), "healthy");
        assert_eq!(RunnerHealth::Healthy.reason(), None);

        let failed = RunnerHealth::failed("image is missing");
        assert_eq!(failed.status(), "failed");
        assert_eq!(failed.reason(), Some("image is missing"));
    }
}
