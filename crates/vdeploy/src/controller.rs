use std::sync::Arc;

use futures_util::StreamExt;
use object_store::{ObjectStore, ObjectStoreExt, path::Path};
use serde::{Deserialize, Serialize};
use uuid::Uuid;
use virlang::{ManifestDeclaration, VirlangManifest};

pub const REQUEST_SUBJECT: &str = "virgil.control.deployments.requested";
pub const PLANNED_SUBJECT: &str = "virgil.control.deployments.planned";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BlobRef {
    pub bucket: String,
    pub key: String,
    pub blake3: String,
    pub size_bytes: u64,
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
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkerDescription {
    pub id: String,
    pub kind: String,
    pub minimum_replicas: u32,
    pub maximum_replicas: u32,
    pub plan: serde_json::Value,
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

pub fn describe(
    request: &DeploymentRequested,
    manifest: &VirlangManifest,
) -> anyhow::Result<SubsystemDeployment> {
    let mut workers = Vec::new();
    for declaration in &manifest.declarations {
        let worker = match declaration {
            ManifestDeclaration::Lane(value) => Some(WorkerDescription {
                id: value.id.clone(),
                kind: "lane".into(),
                minimum_replicas: value.plan.minimum_replicas,
                maximum_replicas: value.plan.maximum_replicas,
                plan: serde_json::to_value(&value.plan)?,
            }),
            ManifestDeclaration::Authority(value) => Some(WorkerDescription {
                id: value.id.clone(),
                kind: "authority".into(),
                minimum_replicas: 1,
                maximum_replicas: value.plan.partitions,
                plan: serde_json::to_value(&value.plan)?,
            }),
            ManifestDeclaration::Projector(value) => Some(WorkerDescription {
                id: value.id.clone(),
                kind: "projector".into(),
                minimum_replicas: 1,
                maximum_replicas: value.plan.partitions,
                plan: serde_json::to_value(&value.plan)?,
            }),
            _ => None,
        };
        if let Some(worker) = worker {
            workers.push(worker);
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
    })
}

pub async fn run(
    client: async_nats::Client,
    store: Arc<dyn ObjectStore>,
    bucket: String,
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
        jetstream
            .publish(PLANNED_SUBJECT, serde_json::to_vec(&deployment)?.into())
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
        let source = "component demo.component {\n implements: virgil:vact@1.0.0\n version: 1.0.0\n abi: virgil:vact@1.0.0\n accepts: [document.raw]\n emits: [fact.candidate]\n}\nsubsystem demo {\n version: 1.0.0\n document_types: [budget]\n external_inputs: [document.raw]\n external_outputs: [fact.candidate]\n lanes: [extract]\n scope: tenant\n}\nlane extract {\n subsystem: demo\n class: target\n engine: vact\n components: [demo.component@1.0.0]\n accepts: [document.raw]\n emits: [fact.candidate]\n minimum_replicas: 2\n maximum_replicas: 4\n concurrency: 1\n ordering: unordered\n audit_subject: virgil.audit.demo.extract\n audit_failure: required\n}";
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
            },
            tenant_id: "t1".into(),
            target_cohort: "default".into(),
        };
        let loaded = read_manifest(&store, &request, "systems").await?;
        let deployment = describe(&request, &loaded)?;
        assert_eq!(deployment.workers[0].id, "extract");
        assert_eq!(deployment.workers[0].minimum_replicas, 2);
        Ok(())
    }
}
