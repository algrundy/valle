use std::sync::Arc;

use futures_util::StreamExt;
use object_store::{ObjectStore, ObjectStoreExt, path::Path};
use serde::{Deserialize, Serialize};
use uuid::Uuid;
use virlang::{ComponentManifest, ComponentType, VirlangManifest};

pub const REQUEST_SUBJECT: &str = "virgil.control.deployments.requested";
pub const PLANNED_SUBJECT: &str = "virgil.control.deployments.planned";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BlobRef {
    pub bucket: String,
    pub key: String,
    pub blake3: String,
    pub size_bytes: u64,
    /// Authorization scope attached when Virgild published the object.
    pub scope: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeploymentRequested {
    pub deployment_id: Uuid,
    pub manifest: BlobRef,
    pub tenant_id: String,
    pub target_cohort: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubsystemDeployment {
    pub deployment_id: Uuid,
    pub manifest_digest: String,
    pub tenant_id: String,
    pub target_cohort: String,
    pub workers: Vec<WorkerDescription>,
    pub retained_roles: Vec<RetainedRoleDescription>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkerDescription {
    pub id: String,
    pub kind: String,
    pub minimum_replicas: u32,
    pub maximum_replicas: u32,
    pub plan: serde_json::Value,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RetainedRoleDescription {
    pub id: String,
    pub kind: String,
    pub minimum_replicas: u32,
    pub maximum_replicas: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeploymentIntent {
    pub schema_version: u32,
    pub deployment_id: Uuid,
    pub manifest_digest: String,
    /// The deployment unit is the subsystem, not each component process.
    pub container: ContainerSpec,
    pub retained_roles: Vec<RetainedRoleDescription>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContainerSpec {
    pub name: String,
    pub image: String,
    pub command: Vec<String>,
    pub dockerfile: String,
    pub workers: Vec<WorkerDescription>,
}

pub async fn read_manifest(
    store: &dyn ObjectStore,
    request: &DeploymentRequested,
    configured_bucket: &str,
) -> anyhow::Result<VirlangManifest> {
    anyhow::ensure!(
        request.manifest.bucket == configured_bucket,
        "deployment references bucket `{}` but vdeploy is bound to `{configured_bucket}`",
        request.manifest.bucket
    );
    anyhow::ensure!(
        request.manifest.scope == request.tenant_id,
        "manifest scope is not authorized for this deployment"
    );
    let bytes = store
        .get(&Path::parse(&request.manifest.key)?)
        .await?
        .bytes()
        .await?;
    anyhow::ensure!(
        bytes.len() as u64 == request.manifest.size_bytes,
        "manifest size does not match its immutable reference"
    );
    let digest = blake3::hash(&bytes).to_hex().to_string();
    anyhow::ensure!(
        digest == request.manifest.blake3,
        "manifest digest does not match its immutable reference"
    );
    Ok(serde_json::from_slice(&bytes)?)
}

pub fn lower_to_intent(
    deployment: SubsystemDeployment,
    subsystem_id: &str,
    image: &str,
) -> DeploymentIntent {
    DeploymentIntent {
        schema_version: 1,
        deployment_id: deployment.deployment_id,
        manifest_digest: deployment.manifest_digest,
        retained_roles: deployment.retained_roles,
        container: ContainerSpec {
            name: safe_name(&format!("virgil-{subsystem_id}")),
            image: image.into(),
            command: vec!["sh".into(), "-c".into(), "printf 'hello world\\n'".into()],
            dockerfile: "FROM alpine:3.20\nCMD [\"sh\", \"-c\", \"printf 'hello world\\\\n'\"]\n"
                .into(),
            workers: deployment.workers,
        },
    }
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

pub fn describe(
    request: &DeploymentRequested,
    manifest: &VirlangManifest,
) -> anyhow::Result<SubsystemDeployment> {
    let subsystem = manifest
        .subsystems
        .first()
        .ok_or_else(|| anyhow::anyhow!("manifest contains no subsystem"))?;
    anyhow::ensure!(
        manifest.subsystems.len() == 1,
        "deployment manifests must contain exactly one subsystem"
    );
    let mut workers = Vec::with_capacity(subsystem.components.len());
    let mut retained_roles = Vec::new();
    for binding in &subsystem.components {
        let component = manifest
            .components
            .iter()
            .find(|component| component.id == binding.component)
            .ok_or_else(|| {
                anyhow::anyhow!(
                    "subsystem references missing component `{}`",
                    binding.component
                )
            })?;
        anyhow::ensure!(
            component.version == binding.version,
            "bound version for `{}` changed after compilation",
            component.id
        );
        let minimum_replicas = configured_number(component, "minimum_replicas", 1)?;
        let maximum_replicas = configured_number(component, "maximum_replicas", minimum_replicas)?;
        anyhow::ensure!(
            maximum_replicas >= minimum_replicas,
            "{} maximum replicas is below its minimum",
            component.id
        );
        let kind = component
            .component_type
            .folder()
            .trim_end_matches('s')
            .to_owned();
        match component.component_type {
            ComponentType::Worker | ComponentType::Fact => workers.push(WorkerDescription {
                id: component.id.clone(),
                kind,
                minimum_replicas,
                maximum_replicas,
                plan: serde_json::to_value(component)?,
            }),
            ComponentType::Authority | ComponentType::Projection => {
                retained_roles.push(RetainedRoleDescription {
                    id: component.id.clone(),
                    kind,
                    minimum_replicas,
                    maximum_replicas,
                })
            }
        }
    }
    anyhow::ensure!(
        !workers.is_empty(),
        "manifest contains no deployable worker pools"
    );
    Ok(SubsystemDeployment {
        deployment_id: request.deployment_id,
        manifest_digest: request.manifest.blake3.clone(),
        tenant_id: request.tenant_id.clone(),
        target_cohort: request.target_cohort.clone(),
        workers,
        retained_roles,
    })
}

fn configured_number(
    component: &ComponentManifest,
    field: &str,
    default: u32,
) -> anyhow::Result<u32> {
    let Some(value) = component.configuration.get(field) else {
        return Ok(default);
    };
    let value = value.trim().trim_matches('"').parse::<u32>()?;
    anyhow::ensure!(value > 0, "{} has a non-positive `{field}`", component.id);
    Ok(value)
}

pub async fn run(
    client: async_nats::Client,
    store: Arc<dyn ObjectStore>,
    bucket: String,
    worker_image: String,
) -> anyhow::Result<()> {
    let jetstream = async_nats::jetstream::new(client);
    let stream = jetstream
        .get_or_create_stream(async_nats::jetstream::stream::Config {
            name: "VIRGIL_CONTROL".into(),
            subjects: vec!["virgil.control.>".into()],
            ..Default::default()
        })
        .await?;
    let consumer = stream
        .get_or_create_consumer(
            "vdeploy",
            async_nats::jetstream::consumer::pull::Config {
                durable_name: Some("vdeploy".into()),
                filter_subject: REQUEST_SUBJECT.into(),
                ..Default::default()
            },
        )
        .await?;
    let mut messages = consumer.messages().await?;
    while let Some(message) = messages.next().await {
        let message = message?;
        let request: DeploymentRequested = serde_json::from_slice(&message.payload)?;
        let manifest = read_manifest(store.as_ref(), &request, &bucket).await?;
        let deployment = describe(&request, &manifest)?;
        let subsystem_id = manifest
            .subsystems
            .first()
            .map(|subsystem| subsystem.id.as_str())
            .ok_or_else(|| anyhow::anyhow!("manifest contains no subsystem"))?;
        let intent = lower_to_intent(deployment, subsystem_id, &worker_image);
        jetstream
            .publish(PLANNED_SUBJECT, serde_json::to_vec(&intent)?.into())
            .await?
            .await?;
        message
            .ack()
            .await
            .map_err(|error| anyhow::anyhow!(error.to_string()))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use object_store::{ObjectStoreExt, PutPayload, memory::InMemory};
    use virlang::{CompileOptions, LanguageProfile};

    #[tokio::test]
    async fn reads_verified_manifest_and_describes_worker_pool() -> anyhow::Result<()> {
        let source = "component demo.component {\n type: worker\n implements: virgil:vact@1.0.0\n version: 1.0.0\n accepts: [document.raw]\n emits: [fact.candidate]\n minimum_replicas: 2\n maximum_replicas: 4\n}\nsubsystem demo {\n type: processing\n version: 1.0.0\n document_types: [budget]\n external_inputs: [document.raw]\n external_outputs: [fact.candidate]\n components: [workers/demo.component@1.0.0]\n scope: tenant\n}";
        let manifest = virlang::compile(source, CompileOptions::system(LanguageProfile::Virgil))?;
        let bytes = serde_json::to_vec(&manifest)?;
        let digest = blake3::hash(&bytes).to_hex().to_string();
        let store = InMemory::new();
        store
            .put(
                &Path::from("manifest.json"),
                PutPayload::from(bytes.clone()),
            )
            .await?;
        let request = DeploymentRequested {
            deployment_id: Uuid::nil(),
            manifest: BlobRef {
                bucket: "systems".into(),
                key: "manifest.json".into(),
                blake3: digest,
                size_bytes: bytes.len() as u64,
                scope: "t1".into(),
            },
            tenant_id: "t1".into(),
            target_cohort: "default".into(),
        };
        let loaded = read_manifest(&store, &request, "systems").await?;
        let deployment = describe(&request, &loaded)?;
        assert_eq!(deployment.workers[0].id, "demo.component");
        assert_eq!(deployment.workers[0].minimum_replicas, 2);
        Ok(())
    }

    #[test]
    fn separates_executable_and_retained_component_types() -> anyhow::Result<()> {
        let source = include_str!("../../virlang/examples/municipal-finance.vir");
        let manifest = virlang::compile(source, CompileOptions::system(LanguageProfile::Virgil))?;
        let request = DeploymentRequested {
            deployment_id: Uuid::nil(),
            manifest: BlobRef {
                bucket: "systems".into(),
                key: "unused".into(),
                blake3: "digest".into(),
                size_bytes: 0,
                scope: "t1".into(),
            },
            tenant_id: "t1".into(),
            target_cohort: "default".into(),
        };
        let deployment = describe(&request, &manifest)?;
        assert!(
            deployment
                .workers
                .iter()
                .any(|worker| worker.kind == "fact")
        );
        assert!(
            deployment
                .retained_roles
                .iter()
                .any(|role| role.kind == "projection")
        );
        Ok(())
    }

    #[tokio::test]
    async fn rejects_unknown_corrupt_malformed_and_unauthorized_manifests() -> anyhow::Result<()> {
        let store = InMemory::new();
        let bytes = b"not-json".to_vec();
        store
            .put(&Path::from("bad.json"), PutPayload::from(bytes.clone()))
            .await?;
        let base = DeploymentRequested {
            deployment_id: Uuid::nil(),
            manifest: BlobRef {
                bucket: "systems".into(),
                key: "bad.json".into(),
                blake3: blake3::hash(&bytes).to_hex().to_string(),
                size_bytes: bytes.len() as u64,
                scope: "t1".into(),
            },
            tenant_id: "t1".into(),
            target_cohort: "default".into(),
        };
        assert!(read_manifest(&store, &base, "systems").await.is_err());
        let mut unknown = base.clone();
        unknown.manifest.key = "missing.json".into();
        assert!(read_manifest(&store, &unknown, "systems").await.is_err());
        let mut corrupt = base.clone();
        corrupt.manifest.blake3 = "0".repeat(64);
        assert!(read_manifest(&store, &corrupt, "systems").await.is_err());
        let mut unauthorized = base;
        unauthorized.tenant_id = "t2".into();
        assert!(
            read_manifest(&store, &unauthorized, "systems")
                .await
                .is_err()
        );
        Ok(())
    }

    #[test]
    fn lowers_described_subsystem_to_one_non_executing_container_intent() {
        let deployment = SubsystemDeployment {
            deployment_id: Uuid::nil(),
            manifest_digest: "abc".into(),
            tenant_id: "t1".into(),
            target_cohort: "default".into(),
            workers: vec![],
            retained_roles: vec![],
        };
        let intent = lower_to_intent(deployment, "demo", "virgil/vworker:dev");
        assert_eq!(intent.container.name, "virgil-demo");
        assert!(intent.container.command.join(" ").contains("hello world"));
        assert!(intent.container.dockerfile.contains("hello world"));
    }
}
