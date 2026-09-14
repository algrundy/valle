use std::sync::Arc;

use object_store::{
    ObjectStore, PutMode, PutOptions, PutPayload, aws::AmazonS3Builder, path::Path,
};
use valang::ValangManifest;
use valle_core::services::NativeServiceDescriptor;

use crate::deploy::{planner, security::ServiceSecurity};
use crate::proto::deploy::{DeploymentConfig, DeploymentPlan};

pub struct Deployer {
    config: DeploymentConfig,
    plans: Arc<dyn ObjectStore>,
    service_security: Option<Arc<ServiceSecurity>>,
    native_services: Vec<NativeServiceDescriptor>,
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
        let native_services = native_services_from_environment()?;
        Ok(Self::with_store(config, Arc::new(plans)).with_native_services(native_services))
    }

    pub fn with_store(config: DeploymentConfig, plans: Arc<dyn ObjectStore>) -> Self {
        Self {
            config,
            plans,
            service_security: None,
            native_services: Vec::new(),
        }
    }

    /// Installs the immutable native descriptors available to this Valled
    /// process. This is the demo adapter; a VGate-backed resolver can feed the
    /// same planner seam once signed native-service releases are published.
    pub fn with_native_services(mut self, descriptors: Vec<NativeServiceDescriptor>) -> Self {
        self.native_services = descriptors;
        self
    }

    /// Installs the Valled-only resource sealing pipeline. If configured,
    /// secret lookup or encryption failure aborts before any plan is
    /// published or staged.
    pub fn with_service_security(mut self, security: Arc<ServiceSecurity>) -> Self {
        self.service_security = Some(security);
        self
    }

    pub async fn deploy(
        &self,
        manifest_digest: &str,
        manifest: &ValangManifest,
    ) -> anyhow::Result<Vec<DeploymentPlan>> {
        let mut deployments = planner::compile(manifest_digest, manifest, &self.config)?;
        planner::attach_native_services(manifest, &mut deployments, &self.native_services)?;
        if let Some(security) = &self.service_security {
            security.configure(&mut deployments).await?;
        }

        for deployment in &deployments {
            for runner in &deployment.runners {
                let bytes = serde_json::to_vec(&runner.plan)?;
                anyhow::ensure!(
                    bytes.len() as u64 == runner.object.size_bytes()
                        && blake3::hash(&bytes).to_hex().as_str() == runner.object.digest().hex(),
                    "compiled runner object reference does not match its plan"
                );
                publish_immutable(self.plans.as_ref(), runner.object.object_key(), &bytes).await?;
            }
            let bytes = serde_json::to_vec(&deployment)?;
            let digest = blake3::hash(&bytes).to_hex().to_string();
            let key = format!(
                "deployment-plans/{}/{digest}.json",
                deployment.deployment_id
            );
            publish_immutable(self.plans.as_ref(), &key, &bytes).await?;
        }
        Ok(deployments)
    }
}

fn native_services_from_environment() -> anyhow::Result<Vec<NativeServiceDescriptor>> {
    let document =
        std::env::var("VALLED_NATIVE_SERVICE_DESCRIPTORS_JSON").unwrap_or_else(|_| "[]".into());
    serde_json::from_str(&document).map_err(|error| {
        anyhow::anyhow!("VALLED_NATIVE_SERVICE_DESCRIPTORS_JSON is invalid: {error}")
    })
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
