use std::sync::Arc;

use async_trait::async_trait;
use object_store::{
    ObjectStore, PutMode, PutOptions, PutPayload, aws::AmazonS3Builder, path::Path,
};
use valang::ValangManifest;
use valle_core::{
    plans::RouteDelivery,
    services::{NativeServiceDescriptor, ServiceResourceKind},
};

use crate::deploy::{
    planner,
    schemas::{NoSchemas, ObjectStoreSchemas, SchemaSource, validate_native_configurations},
    security::service::provider::ServiceSecurity,
};
use crate::proto::{
    deploy::{DeploymentConfig, DeploymentPlan},
    transform::{TransformBindingAuthority, deployment_transform_bindings},
};

/// Confirms each transform binding has something it can run before a
/// deployment that carries it is published. Implemented by the PostgreSQL
/// catalog; injected so planning stays free of database access.
#[async_trait]
pub trait TransformCatalogPreflight: Send + Sync {
    async fn preflight(&self, bindings: &[TransformBindingAuthority]) -> anyhow::Result<()>;
}

pub struct Deployer {
    config: DeploymentConfig,
    plans: Arc<dyn ObjectStore>,
    service_security: Option<Arc<ServiceSecurity>>,
    native_services: Vec<NativeServiceDescriptor>,
    schemas: Arc<dyn SchemaSource>,
    transform_catalog: Option<Arc<dyn TransformCatalogPreflight>>,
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
        let schemas = Arc::new(ObjectStoreSchemas::new(config.clone()));
        Ok(Self::with_store(config, Arc::new(plans))
            .with_native_services(native_services)
            .with_schema_source(schemas))
    }

    pub fn with_store(config: DeploymentConfig, plans: Arc<dyn ObjectStore>) -> Self {
        Self {
            config,
            plans,
            service_security: None,
            native_services: Vec::new(),
            schemas: Arc::new(NoSchemas),
            transform_catalog: None,
        }
    }

    /// Installs where pinned configuration schemas are read from. Without
    /// one, any deployment containing a native service is refused.
    pub fn with_schema_source(mut self, schemas: Arc<dyn SchemaSource>) -> Self {
        self.schemas = schemas;
        self
    }

    /// Installs the transform catalog consulted before publication. Without
    /// one, any deployment carrying a transform binding is refused.
    pub fn with_transform_catalog(mut self, catalog: Arc<dyn TransformCatalogPreflight>) -> Self {
        self.transform_catalog = Some(catalog);
        self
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
        // Route plans are dispatched by Vroster once a worker produces an
        // output. Allow direct acyclic routes; keep dedupe routes and cycles
        // blocked until the Vdupe admission path is implemented.
        for deployment in &deployments {
            for runner in &deployment.runners {
                for route in &runner.plan.routes {
                    anyhow::ensure!(
                        route.delivery == RouteDelivery::Direct,
                        "world `{}` declares route `{}` with dedupe delivery; dedupe routes \
                         are blocked until Vdupe admission is implemented",
                        deployment.world_id,
                        route.route_id
                    );
                }
            }
        }
        planner::attach_native_services(manifest, &mut deployments, &self.native_services)?;
        // Valled is the last process to see a service's configuration before
        // it is mounted, so the pinned schema is enforced here, not trusted to
        // VAPI's earlier check.
        validate_native_configurations(&deployments, self.schemas.as_ref()).await?;
        self.preflight_transforms(&deployments).await?;
        match &self.service_security {
            Some(security) => security.configure(&mut deployments).await?,
            // Nothing below this point can supply a credential, so a service
            // that needs one must fail here — before a plan is published, a
            // candidate is staged, or a pod is rendered. A deployment that got
            // as far as a running pod with an empty resource directory would
            // pass every probe and fail on first use.
            None => refuse_credentialed_services(&deployments)?,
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

    /// Every transform binding must have an active, contract-compatible
    /// transform in its namespace before anything is published or staged. The
    /// deployment pins the namespace and contracts, never a digest: which
    /// revision runs is resolved per job.
    async fn preflight_transforms(&self, deployments: &[DeploymentPlan]) -> anyhow::Result<()> {
        let mut bindings = Vec::new();
        for deployment in deployments {
            bindings.extend(deployment_transform_bindings(deployment)?);
        }
        if bindings.is_empty() {
            return Ok(());
        }
        let catalog = self.transform_catalog.as_ref().ok_or_else(|| {
            anyhow::anyhow!(
                "world `{}` declares transform binding `{}`, but no transform catalog is \
                 configured",
                bindings[0].world_id,
                bindings[0].binding_id
            )
        })?;
        catalog.preflight(&bindings).await
    }
}

/// Rejects any resolved native service that declares required resource kinds
/// while no sealing pipeline is installed.
fn refuse_credentialed_services(deployments: &[DeploymentPlan]) -> anyhow::Result<()> {
    for deployment in deployments {
        for runner in &deployment.runners {
            let Some(descriptor) = runner
                .service
                .as_ref()
                .and_then(|service| service.native.as_ref())
                .map(|native| &native.descriptor)
            else {
                continue;
            };
            anyhow::ensure!(
                descriptor.required_resources.is_empty(),
                "service `{}` in world `{}` requires {} credentials, but no service \
                 security is configured; set VALLED_SERVICE_RESOURCES_FILE, \
                 VALLED_SERVICE_RECIPIENT_KEY_ID, and VALLED_SERVICE_RECIPIENT_KEYS_JSON",
                runner.plan.tram_id,
                deployment.world_id,
                descriptor
                    .required_resources
                    .iter()
                    .map(ServiceResourceKind::to_string)
                    .collect::<Vec<_>>()
                    .join(", ")
            );
        }
    }
    Ok(())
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
