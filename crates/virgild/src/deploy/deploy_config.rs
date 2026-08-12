use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::deploy::{
    aux::{boolean, optional, required},
    container::{ContainerSpec, RetainedRole},
};

#[derive(Debug, Clone)]
pub struct DeploymentConfig {
    pub worker_image: String,
    pub plan_bucket: String,
    pub minio_endpoint: String,
    pub minio_region: String,
    pub minio_access_key: String,
    pub minio_secret_key: String,
    pub minio_allow_http: bool,
    pub nats_url: String,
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
            nats_url: optional("NATS_URL", "nats://127.0.0.1:4222"),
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
    pub instances: Vec<DeployedInstance>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeployedInstance {
    pub replica: u32,
    pub container_id: String,
    pub container_name: String,
    pub status: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeploymentIntent {
    pub schema_version: u32,
    pub deployment_id: Uuid,
    pub manifest_digest: String,
    /// Exactly one container is emitted for the Virlang subsystem.
    pub container: ContainerSpec,
    /// Complete inputs for a privileged deployment agent to render workloads.
    pub workers: Vec<DeployedWorker>,
}
