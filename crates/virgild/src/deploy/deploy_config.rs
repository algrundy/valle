use serde::{Deserialize, Serialize};
use uuid::Uuid;
use virgil_core::plans::LanePlan;

use crate::deploy::container::{ContainerSpec, RetainedRole};

#[derive(Debug, Clone)]
pub struct DeploymentConfig {
    pub worker_image: String,
    pub plan_bucket: String,
    pub minio_endpoint: String,
    pub minio_region: String,
    pub minio_access_key: String,
    pub minio_secret_key: String,
    pub minio_allow_http: bool,
}

impl DeploymentConfig {
    pub fn from_environment() -> anyhow::Result<Self> {
        Ok(Self {
            worker_image: required("VIRGIL_WORKER_IMAGE")?,
            plan_bucket: optional("VIRGIL_PLAN_BUCKET", "virgil-plans"),
            minio_endpoint: required("MINIO_ENDPOINT")?,
            minio_region: optional("MINIO_REGION", "us-east-1"),
            minio_access_key: required("MINIO_ACCESS_KEY")?,
            minio_secret_key: required("MINIO_SECRET_KEY")?,
            minio_allow_http: boolean("MINIO_ALLOW_HTTP", false)?,
        })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeploymentReceipt {
    pub deployment_id: Uuid,
    /// Declarative hand-off for an external, privileged deployment agent.
    pub intent: DeploymentIntent,
    pub workers: Vec<DeployedWorker>,
    pub retained_roles: Vec<RetainedRole>,
    /// One entry per lane, so activation can persist each lane's exact plan
    /// as the trusted authority `ControlPlane::schedule` resolves against.
    #[serde(default)]
    pub lane_plans: Vec<ActiveLanePlan>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActiveLanePlan {
    pub plan: LanePlan,
    pub plan_digest: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeployedWorker {
    pub worker_id: String,
    pub worker_kind: String,
    pub minimum_replicas: u32,
    pub maximum_replicas: u32,
    pub desired_replicas: u32,
    pub input_subject: String,
    pub output_subject: String,
    pub plan_bucket: String,
    pub plan_key: String,
    pub plan_digest: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeploymentIntent {
    pub schema_version: u32,
    pub deployment_id: Uuid,
    pub subsystem_id: String,
    pub manifest_digest: String,
    /// Generic runtime template applied to each lane workload.
    pub container: ContainerSpec,
    /// Complete inputs for a privileged deployment agent to render workloads.
    pub workers: Vec<DeployedWorker>,
}

fn required(name: &str) -> anyhow::Result<String> {
    let value = std::env::var(name).map_err(|_| anyhow::anyhow!("{name} is required"))?;
    anyhow::ensure!(!value.trim().is_empty(), "{name} cannot be empty");
    Ok(value)
}

fn optional(name: &str, default: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| default.into())
}

fn boolean(name: &str, default: bool) -> anyhow::Result<bool> {
    match std::env::var(name) {
        Ok(value) => Ok(value.parse()?),
        Err(std::env::VarError::NotPresent) => Ok(default),
        Err(error) => Err(error.into()),
    }
}
