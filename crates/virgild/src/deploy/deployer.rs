use std::sync::Arc;

use object_store::{
    ObjectStore, PutMode, PutOptions, PutPayload, aws::AmazonS3Builder, path::Path,
};
use uuid::Uuid;
use virlang::VirlangManifest;

use crate::deploy::{
    component::CompiledComponent,
    container::ContainerSpec,
    deploy_config::{ActiveComponentPlan, DeploymentConfig, DeploymentIntent, DeploymentReceipt},
    manifest::ManifestIndex,
};

pub struct Deployer {
    config: DeploymentConfig,
    plans: Arc<dyn ObjectStore>,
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
        Ok(Self::with_store(config, Arc::new(plans)))
    }

    /// Dependency-injection seam for deterministic tests and alternate stores.
    pub fn with_store(config: DeploymentConfig, plans: Arc<dyn ObjectStore>) -> Self {
        Self { config, plans }
    }

    pub async fn deploy(
        &self,
        manifest_digest: &str,
        manifest: &VirlangManifest,
    ) -> anyhow::Result<DeploymentReceipt> {
        let bundle =
            DeploymentBundle::compile(Uuid::now_v7(), manifest_digest, manifest, &self.config)?;

        for object in &bundle.objects {
            publish_immutable(self.plans.as_ref(), object).await?;
        }
        let intent = StoredObject::intent(&bundle.receipt.intent)?;
        publish_immutable(self.plans.as_ref(), &intent).await?;
        Ok(bundle.receipt)
    }
}

/// Pure result of lowering one manifest. Side effects happen only after this
/// value has been constructed successfully.
pub struct DeploymentBundle {
    pub receipt: DeploymentReceipt,
    objects: Vec<StoredObject>,
}

impl DeploymentBundle {
    pub fn compile(
        deployment_id: Uuid,
        manifest_digest: &str,
        manifest: &VirlangManifest,
        config: &DeploymentConfig,
    ) -> anyhow::Result<Self> {
        let index = ManifestIndex::new(manifest)?;
        let components = index
            .runnable_components()
            .map(|(binding, component)| {
                CompiledComponent::compile(&index, binding, component, &config.plan_bucket)
            })
            .collect::<anyhow::Result<Vec<_>>>()?;

        let workers = components
            .iter()
            .map(|lane| lane.worker.clone())
            .collect::<Vec<_>>();
        let component_plans = components
            .iter()
            .map(|component| ActiveComponentPlan {
                plan: component.plan.clone(),
                plan_digest: component.worker.plan_digest.clone(),
            })
            .collect::<Vec<_>>();
        let intent = DeploymentIntent {
            schema_version: 1,
            deployment_id,
            subsystem_id: index.subsystem_id().into(),
            manifest_digest: manifest_digest.into(),
            container: ContainerSpec::vworker(&config.worker_image),
            workers: workers.clone(),
        };
        let receipt = DeploymentReceipt {
            deployment_id,
            intent,
            workers,
            retained_roles: index.retained_roles().to_vec(),
            component_plans,
        };
        let objects = components
            .into_iter()
            .map(|component| StoredObject {
                key: component.worker.plan_key,
                bytes: component.bytes,
            })
            .collect();
        Ok(Self { receipt, objects })
    }

    pub fn plan_count(&self) -> usize {
        self.objects.len()
    }
}

struct StoredObject {
    key: String,
    bytes: Vec<u8>,
}

impl StoredObject {
    fn intent(intent: &DeploymentIntent) -> anyhow::Result<Self> {
        let bytes = serde_json::to_vec(intent)?;
        let digest = blake3::hash(&bytes).to_hex().to_string();
        Ok(Self {
            key: format!("deployment-intents/{}/{digest}.json", intent.deployment_id),
            bytes,
        })
    }
}

async fn publish_immutable(store: &dyn ObjectStore, object: &StoredObject) -> anyhow::Result<()> {
    let result = store
        .put_opts(
            &Path::parse(&object.key)?,
            PutPayload::from(object.bytes.clone()),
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
