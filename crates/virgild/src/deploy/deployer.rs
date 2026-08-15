use std::sync::Arc;

use object_store::{
    ObjectStore, PutMode, PutOptions, PutPayload, aws::AmazonS3Builder, path::Path,
};
use uuid::Uuid;
use virgil_core::objects::ObjectRef;
use virlang::VirlangManifest;

use crate::deploy::deploy_config::{ContainerSpec, DeployedTram, DeploymentConfig, DeploymentPlan};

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

    pub fn with_store(config: DeploymentConfig, plans: Arc<dyn ObjectStore>) -> Self {
        Self { config, plans }
    }

    pub async fn deploy(
        &self,
        manifest_digest: &str,
        manifest: &VirlangManifest,
    ) -> anyhow::Result<DeploymentPlan> {
        let sys = vdeploy::compile(manifest)?;
        let mut prepared = Vec::with_capacity(sys.trams.len());
        for tram in sys.trams {
            let (bytes, digest) = vdeploy::encode_tram(&tram)?;
            let key = vdeploy::tram_object_key(&tram, &digest);
            let object = ObjectRef::immutable(
                "primary",
                &self.config.plan_bucket,
                &key,
                digest,
                bytes.len() as u64,
                "application/json",
            )?;
            prepared.push((
                DeployedTram {
                    desired_replicas: tram.worker.minimum_replicas,
                    plan: tram,
                    object,
                },
                bytes,
            ));
        }

        for (tram, bytes) in &prepared {
            publish_immutable(self.plans.as_ref(), tram.object.object_key(), bytes).await?;
        }

        let deployment = DeploymentPlan {
            schema_version: 1,
            deployment_id: Uuid::now_v7(),
            subsystem_id: sys.subsystem_id,
            manifest_digest: manifest_digest.into(),
            container: ContainerSpec::vworker(&self.config.worker_image),
            trams: prepared.into_iter().map(|(tram, _)| tram).collect(),
            services: sys.services,
        };
        let bytes = serde_json::to_vec(&deployment)?;
        let digest = blake3::hash(&bytes).to_hex().to_string();
        let key = format!(
            "deployment-plans/{}/{digest}.json",
            deployment.deployment_id
        );
        publish_immutable(self.plans.as_ref(), &key, &bytes).await?;
        Ok(deployment)
    }
}

async fn publish_immutable(store: &dyn ObjectStore, key: &str, bytes: &[u8]) -> anyhow::Result<()> {
    let result = store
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
