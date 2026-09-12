use serde::{Deserialize, Serialize};
use uuid::Uuid;
use valle_core::{objects::ObjectRef, plans::SystemRunnerPlan};

use crate::proto::aux::{boolean, optional, required};
use crate::proto::security::VworkerServiceConfig;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeploymentPlan {
    pub schema_version: u32,
    pub deployment_id: Uuid,
    pub world_id: String,
    pub manifest_digest: String,
    pub container: ContainerSpec,
    pub runners: Vec<DeployedRunner>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeployedRunner {
    pub plan: SystemRunnerPlan,
    pub object: ObjectRef,
    pub minimum_replicas: u32,
    pub maximum_replicas: u32,
    pub desired_replicas: u32,
    /// Present only for a resident service lane. Kept outside the immutable
    /// component plan because it contains deployment-specific ciphertext and
    /// can rotate independently from the signed component release.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub service: Option<VworkerServiceConfig>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContainerSpec {
    pub image: String,
    pub args: Vec<String>,
}

impl ContainerSpec {
    pub fn vworker(image: impl Into<String>) -> Self {
        Self {
            image: image.into(),
            args: vec!["run".into()],
        }
    }
}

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
            worker_image: required("VALLE_WORKER_IMAGE")?,
            plan_bucket: optional("VALLE_PLAN_BUCKET", "valle-plans"),
            minio_endpoint: required("MINIO_ENDPOINT")?,
            minio_region: optional("MINIO_REGION", "us-east-1"),
            minio_access_key: required("MINIO_ACCESS_KEY")?,
            minio_secret_key: required("MINIO_SECRET_KEY")?,
            minio_allow_http: boolean("MINIO_ALLOW_HTTP", false)?,
        })
    }
}
