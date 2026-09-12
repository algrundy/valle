use serde::{Deserialize, Deserializer, Serialize, de};
use uuid::Uuid;
use valle_core::{
    objects::ObjectRef,
    plans::{ReplicaElasticity, ReplicaPolicy, ScaleToZeroPolicy, SystemRunnerPlan},
};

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

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DeployedRunner {
    pub plan: SystemRunnerPlan,
    pub object: ObjectRef,
    /// The permitted replica range (baseline + elasticity + scale-to-zero
    /// policy). Immutable policy, not live state — the mutable desired
    /// replica target lives in PostgreSQL (`deployment_workers.desired_replicas`),
    /// not here.
    pub replicas: ReplicaPolicy,
    /// Present only for a resident service lane. Kept outside the immutable
    /// component plan because it contains deployment-specific ciphertext and
    /// can rotate independently from the signed component release.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub service: Option<VworkerServiceConfig>,
}

#[derive(Deserialize)]
struct DeployedRunnerWire {
    plan: SystemRunnerPlan,
    object: ObjectRef,
    #[serde(default)]
    replicas: Option<ReplicaPolicy>,
    #[serde(default)]
    minimum_replicas: Option<u32>,
    #[serde(default)]
    maximum_replicas: Option<u32>,
    #[serde(default)]
    desired_replicas: Option<u32>,
    #[serde(default)]
    service: Option<VworkerServiceConfig>,
}

impl<'de> Deserialize<'de> for DeployedRunner {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let wire = DeployedRunnerWire::deserialize(deserializer)?;
        let replicas = match wire.replicas {
            Some(replicas) => replicas,
            None => legacy_replica_policy(
                wire.minimum_replicas
                    .ok_or_else(|| de::Error::missing_field("replicas"))?,
                wire.maximum_replicas
                    .ok_or_else(|| de::Error::missing_field("replicas"))?,
                wire.desired_replicas
                    .ok_or_else(|| de::Error::missing_field("replicas"))?,
            )
            .map_err(de::Error::custom)?,
        };

        Ok(Self {
            plan: wire.plan,
            object: wire.object,
            replicas,
            service: wire.service,
        })
    }
}

/// Converts the replica bounds carried by schema-4 deployment plans into the
/// baseline-centered schema-5 policy without changing the permitted range.
///
/// Legacy plans had no idle-duration concept. A zero minimum therefore remains
/// explicitly authorized but has no inferred duration; existing deployments
/// keep their recorded live desired state in PostgreSQL rather than acquiring
/// new scaling behavior during deserialization.
fn legacy_replica_policy(
    minimum: u32,
    maximum: u32,
    desired: u32,
) -> Result<ReplicaPolicy, String> {
    if minimum > maximum {
        return Err(format!(
            "legacy minimum replicas {minimum} exceeds maximum replicas {maximum}"
        ));
    }
    if desired < minimum || desired > maximum {
        return Err(format!(
            "legacy desired replicas {desired} is outside permitted range {minimum}..={maximum}"
        ));
    }

    Ok(ReplicaPolicy {
        baseline: desired,
        elasticity: ReplicaElasticity {
            down: desired - minimum,
            up: maximum - desired,
        },
        zero: ScaleToZeroPolicy {
            allowed: minimum == 0,
            after_idle_ms: None,
        },
    })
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
