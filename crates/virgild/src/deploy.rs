use std::collections::{BTreeMap, BTreeSet};

use object_store::{
    ObjectStore, ObjectStoreExt, PutMode, PutOptions, PutPayload, aws::AmazonS3Builder, path::Path,
};
use serde::{Deserialize, Serialize};
use tokio::process::Command;
use uuid::Uuid;
use virgil_core::{
    audit::{AuditFailurePolicy, AuditPlan, AuditSinkPlan},
    components::{ComponentId, ComponentVersion, ContractId, HostCapability},
    plans::{
        ComponentSelector, DeploymentPlan, InputTransport, OutputTransport, PipelinePlan,
        ScopePolicy, SecurityPlan, StageLimits, StagePlan, SubsystemPlan, TransportPlan,
        WorkerPlan,
    },
};
use virlang::{ManifestDeclaration, SubsystemScope, VirlangManifest};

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
    pub docker_binary: String,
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
            docker_binary: optional("VIRGIL_DOCKER_BINARY", "docker"),
        })
    }
}

pub struct Deployer {
    config: DeploymentConfig,
    plans: Box<dyn ObjectStore>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeploymentReceipt {
    pub deployment_id: Uuid,
    pub workers: Vec<DeployedWorker>,
    pub retained_roles: Vec<RetainedRole>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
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

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeployedInstance {
    pub replica: u32,
    pub container_id: String,
    pub container_name: String,
    pub status: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RetainedRole {
    pub id: String,
    pub kind: String,
    pub minimum_replicas: u32,
    pub maximum_replicas: u32,
}

impl Deployer {
    pub fn new(config: DeploymentConfig) -> anyhow::Result<Self> {
        let plans = AmazonS3Builder::new()
            .with_endpoint(&config.minio_endpoint)
            .with_bucket_name(&config.plan_bucket)
            .with_region(&config.minio_region)
            .with_access_key_id(&config.minio_access_key)
            .with_secret_access_key(&config.minio_secret_key)
            .with_allow_http(config.minio_allow_http)
            .with_virtual_hosted_style_request(false)
            .build()?;
        Ok(Self {
            config,
            plans: Box::new(plans),
        })
    }

    pub async fn deploy(
        &self,
        manifest_digest: &str,
        manifest: &VirlangManifest,
    ) -> anyhow::Result<DeploymentReceipt> {
        let deployment_id = Uuid::now_v7();
        let subsystem = subsystem(manifest)?;
        let components = components(manifest);
        let mut workers = Vec::new();
        let mut retained_roles = Vec::new();
        for declaration in &manifest.declarations {
            match declaration {
                ManifestDeclaration::Lane(lane) => {
                    let input_subject = format!("virgil.systems.{}.{}.jobs", subsystem.id, lane.id);
                    let output_subject =
                        format!("virgil.systems.{}.{}.results", subsystem.id, lane.id);
                    let plan = lane_plan(
                        &subsystem.id,
                        subsystem.plan.scope,
                        lane,
                        &components,
                        &input_subject,
                        &output_subject,
                    )?;
                    let bytes = serde_json::to_vec(&plan)?;
                    let plan_digest = blake3::hash(&bytes).to_hex().to_string();
                    let plan_key = format!(
                        "deployments/{}/{}/{}.json",
                        subsystem.id, lane.id, plan_digest
                    );
                    self.publish_plan(&plan_key, &bytes).await?;
                    let mut instances = Vec::new();
                    for replica in 0..lane.plan.minimum_replicas {
                        instances.push(
                            self.start_worker(
                                deployment_id,
                                manifest_digest,
                                &lane.id,
                                replica,
                                &plan_key,
                                &plan_digest,
                            )
                            .await?,
                        );
                    }
                    workers.push(DeployedWorker {
                        worker_id: lane.id.clone(),
                        worker_kind: "lane".into(),
                        minimum_replicas: lane.plan.minimum_replicas,
                        maximum_replicas: lane.plan.maximum_replicas,
                        desired_replicas: lane.plan.minimum_replicas,
                        input_subject,
                        output_subject,
                        plan_bucket: self.config.plan_bucket.clone(),
                        plan_key,
                        plan_digest,
                        instances,
                    });
                }
                ManifestDeclaration::Authority(value) => retained_roles.push(RetainedRole {
                    id: value.id.clone(),
                    kind: "authority".into(),
                    minimum_replicas: 1,
                    maximum_replicas: value.plan.partitions,
                }),
                ManifestDeclaration::Projector(value) => retained_roles.push(RetainedRole {
                    id: value.id.clone(),
                    kind: "projector".into(),
                    minimum_replicas: 1,
                    maximum_replicas: value.plan.partitions,
                }),
                _ => {}
            }
        }
        anyhow::ensure!(!workers.is_empty(), "manifest contains no deployable lanes");
        Ok(DeploymentReceipt {
            deployment_id,
            workers,
            retained_roles,
        })
    }

    async fn publish_plan(&self, key: &str, bytes: &[u8]) -> anyhow::Result<()> {
        let result = self
            .plans
            .put_opts(
                &Path::parse(key)?,
                PutPayload::from(bytes.to_vec()),
                PutOptions {
                    mode: PutMode::Create,
                    ..Default::default()
                },
            )
            .await;
        match result {
            Ok(_) | Err(object_store::Error::AlreadyExists { .. }) => Ok(()),
            Err(error) => Err(error.into()),
        }
    }

    async fn start_worker(
        &self,
        deployment_id: Uuid,
        manifest_digest: &str,
        worker_id: &str,
        replica: u32,
        plan_key: &str,
        plan_digest: &str,
    ) -> anyhow::Result<DeployedInstance> {
        let container_name = safe_name(&format!("virgil-{deployment_id}-{worker_id}-{replica}"));
        let output = Command::new(&self.config.docker_binary)
            .args([
                "run",
                "--detach",
                "--name",
                &container_name,
                "--restart",
                "unless-stopped",
            ])
            .args(["--label", "virgil.managed=true"])
            .args(["--label", &format!("virgil.deployment_id={deployment_id}")])
            .args([
                "--label",
                &format!("virgil.manifest_digest={manifest_digest}"),
            ])
            .args(["--env", "VWORKER_PLAN_STORE=primary"])
            .args([
                "--env",
                &format!("VWORKER_PLAN_BUCKET={}", self.config.plan_bucket),
            ])
            .args(["--env", &format!("VWORKER_PLAN_KEY={plan_key}")])
            .args(["--env", &format!("VWORKER_PLAN_BLAKE3={plan_digest}")])
            .args([
                "--env",
                &format!("MINIO_ENDPOINT={}", self.config.minio_endpoint),
            ])
            .args([
                "--env",
                &format!("MINIO_REGION={}", self.config.minio_region),
            ])
            .args([
                "--env",
                &format!("MINIO_ACCESS_KEY={}", self.config.minio_access_key),
            ])
            .args([
                "--env",
                &format!("MINIO_SECRET_KEY={}", self.config.minio_secret_key),
            ])
            .args([
                "--env",
                &format!("MINIO_ALLOW_HTTP={}", self.config.minio_allow_http),
            ])
            .args(["--env", &format!("NATS_URL={}", self.config.nats_url)])
            .arg(&self.config.worker_image)
            .arg("run")
            .output()
            .await?;
        anyhow::ensure!(
            output.status.success(),
            "docker failed to start worker: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        );
        let container_id = String::from_utf8(output.stdout)?.trim().to_owned();
        tokio::time::sleep(std::time::Duration::from_millis(250)).await;
        let inspected = Command::new(&self.config.docker_binary)
            .args(["inspect", "--format", "{{.State.Running}}", &container_id])
            .output()
            .await?;
        let running = inspected.status.success()
            && String::from_utf8_lossy(&inspected.stdout).trim() == "true";
        if !running {
            let _ = Command::new(&self.config.docker_binary)
                .args(["rm", "--force", &container_id])
                .output()
                .await;
            anyhow::bail!(
                "worker container `{container_name}` exited during startup; vworker runtime assembly may be incomplete"
            );
        }
        Ok(DeployedInstance {
            replica,
            container_id,
            container_name,
            status: "started".into(),
        })
    }
}

fn subsystem(
    manifest: &VirlangManifest,
) -> anyhow::Result<&virlang::DeclarationManifest<virlang::SubsystemPlan>> {
    manifest
        .declarations
        .iter()
        .find_map(|value| match value {
            ManifestDeclaration::Subsystem(value) => Some(value.as_ref()),
            _ => None,
        })
        .ok_or_else(|| anyhow::anyhow!("manifest contains no subsystem"))
}

fn components(
    manifest: &VirlangManifest,
) -> BTreeMap<String, &virlang::DeclarationManifest<virlang::ComponentPlan>> {
    manifest
        .declarations
        .iter()
        .filter_map(|value| match value {
            ManifestDeclaration::Component(value) => Some((value.id.clone(), value.as_ref())),
            _ => None,
        })
        .collect()
}

fn lane_plan(
    subsystem_id: &str,
    scope: SubsystemScope,
    lane: &virlang::DeclarationManifest<virlang::LanePlan>,
    components: &BTreeMap<String, &virlang::DeclarationManifest<virlang::ComponentPlan>>,
    input_subject: &str,
    output_subject: &str,
) -> anyhow::Result<DeploymentPlan> {
    let stages = lane
        .plan
        .components
        .iter()
        .enumerate()
        .map(|(index, binding)| {
            let component = components.get(&binding.component.0).ok_or_else(|| {
                anyhow::anyhow!(
                    "component `{}` is not declared in the manifest",
                    binding.component.0
                )
            })?;
            Ok(StagePlan {
                id: format!("{}-{index}", binding.component.0),
                component: ComponentSelector {
                    id: ComponentId::declared(&binding.component.0)?,
                    version: Some(ComponentVersion::declared(&binding.version)?),
                },
                accepts: component
                    .plan
                    .accepts
                    .iter()
                    .map(|value| ContractId::declared(&value.0))
                    .collect::<Result<BTreeSet<_>, _>>()?,
                emits: component
                    .plan
                    .emits
                    .iter()
                    .map(|value| ContractId::declared(&value.0))
                    .collect::<Result<BTreeSet<_>, _>>()?,
                capabilities: BTreeSet::from([
                    HostCapability::ReadInputObject,
                    HostCapability::WriteOutputObject,
                ]),
                limits: StageLimits {
                    maximum_memory_bytes: 64 * 1024 * 1024,
                    maximum_fuel: 10_000_000,
                    timeout_ms: 30_000,
                    maximum_output_bytes: 16 * 1024 * 1024,
                },
            })
        })
        .collect::<anyhow::Result<Vec<_>>>()?;
    let (sink, failure_policy) = match &lane.plan.audit.sink {
        virlang::AuditSinkPlan::Snoop { subject } => (
            AuditSinkPlan::Snoop {
                subject: subject.clone(),
            },
            match lane.plan.audit.failure_policy {
                virlang::AuditFailurePolicy::Required => AuditFailurePolicy::Required,
                virlang::AuditFailurePolicy::BestEffort => AuditFailurePolicy::BestEffort,
            },
        ),
    };
    let plan = DeploymentPlan {
        schema_version: 1,
        subsystem: SubsystemPlan {
            id: format!("{subsystem_id}-{}", lane.id),
            pipeline: PipelinePlan { stages },
            security: SecurityPlan {
                scope: match scope {
                    SubsystemScope::Public => ScopePolicy::PublicOnly,
                    SubsystemScope::Tenant => ScopePolicy::TenantOnly,
                    SubsystemScope::PublicOrTenant => ScopePolicy::PublicOrTenant,
                },
            },
            transport: TransportPlan {
                input: InputTransport::Nats {
                    subject: input_subject.into(),
                    consumer: format!("vworker-{subsystem_id}-{}", lane.id),
                },
                output: OutputTransport::Nats {
                    subject: output_subject.into(),
                },
            },
            audit: AuditPlan {
                sink,
                failure_policy,
            },
        },
        worker: WorkerPlan {
            artifact_cache_bytes: 256 * 1024 * 1024,
            compiled_cache_bytes: 256 * 1024 * 1024,
            maximum_concurrency: lane.plan.concurrency,
        },
    };
    plan.validate()?;
    Ok(plan)
}

fn safe_name(value: &str) -> String {
    value
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() || matches!(character, '-' | '_') {
                character
            } else {
                '-'
            }
        })
        .collect()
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

#[cfg(test)]
mod tests {
    use super::*;
    use virlang::{CompileOptions, LanguageProfile};

    #[test]
    fn lowers_a_lane_to_one_immutable_worker_plan() {
        let source = r#"
component demo.component {
 implements: virgil:vact@1.0.0
 version: 1.0.0
 abi: virgil:vact@1.0.0
 accepts: [document.raw]
 emits: [fact.candidate]
}
subsystem demo {
 version: 1.0.0
 document_types: [budget]
 external_inputs: [document.raw]
 external_outputs: [fact.candidate]
 lanes: [extract]
 scope: tenant
}
lane extract {
 subsystem: demo
 class: target
 engine: vact
 components: [demo.component@1.0.0]
 accepts: [document.raw]
 emits: [fact.candidate]
 minimum_replicas: 1
 maximum_replicas: 4
 concurrency: 2
 ordering: unordered
 audit_subject: virgil.audit.demo.extract
 audit_failure: required
}
"#;
        let manifest =
            virlang::compile(source, CompileOptions::system(LanguageProfile::Virgil)).unwrap();
        let subsystem = subsystem(&manifest).unwrap();
        let components = components(&manifest);
        let lane = manifest
            .declarations
            .iter()
            .find_map(|value| match value {
                ManifestDeclaration::Lane(value) => Some(value.as_ref()),
                _ => None,
            })
            .unwrap();
        let plan = lane_plan(
            &subsystem.id,
            subsystem.plan.scope,
            lane,
            &components,
            "virgil.systems.demo.extract.jobs",
            "virgil.systems.demo.extract.results",
        )
        .unwrap();
        assert_eq!(plan.subsystem.pipeline.stages.len(), 1);
        assert_eq!(plan.worker.maximum_concurrency, 2);
        assert!(
            matches!(plan.subsystem.transport.input, InputTransport::Nats { ref subject, .. } if subject == "virgil.systems.demo.extract.jobs")
        );
    }
}
