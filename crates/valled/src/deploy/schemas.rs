//! The authoritative configuration gate for native services.
//!
//! VAPI validates a drawing's settings while a person edits, but Valled is the
//! process that stages pods, so it repeats the check against bytes it fetched
//! itself. Each descriptor pins its schema by digest; a schema that cannot be
//! fetched, does not match its pin, does not compile, or rejects the rendered
//! `service.json` stops the deployment before any plan is published.

use std::{collections::BTreeMap, sync::Arc};

use async_trait::async_trait;
use object_store::{ObjectStore, ObjectStoreExt, aws::AmazonS3Builder, path::Path};
use tokio::sync::Mutex;
use valle_core::{config_schema::ConfigurationSchema, objects::ObjectRef};

use crate::proto::deploy::{DeploymentConfig, DeploymentPlan};

#[async_trait]
pub trait SchemaSource: Send + Sync {
    /// Returns the stored bytes. Verification against the reference is the
    /// caller's job, so a source cannot vouch for what it returns.
    async fn fetch(&self, reference: &ObjectRef) -> anyhow::Result<Vec<u8>>;
}

/// Reads schemas from the MinIO deployment Valled already publishes plans to,
/// in whichever bucket each reference names.
pub struct ObjectStoreSchemas {
    config: DeploymentConfig,
    buckets: Mutex<BTreeMap<String, Arc<dyn ObjectStore>>>,
}

impl ObjectStoreSchemas {
    pub fn new(config: DeploymentConfig) -> Self {
        Self {
            config,
            buckets: Mutex::new(BTreeMap::new()),
        }
    }

    async fn bucket(&self, bucket: &str) -> anyhow::Result<Arc<dyn ObjectStore>> {
        let mut buckets = self.buckets.lock().await;
        if let Some(store) = buckets.get(bucket) {
            return Ok(Arc::clone(store));
        }
        let store: Arc<dyn ObjectStore> = Arc::new(
            AmazonS3Builder::new()
                .with_endpoint(&self.config.minio_endpoint)
                .with_bucket_name(bucket)
                .with_region(&self.config.minio_region)
                .with_access_key_id(&self.config.minio_access_key)
                .with_secret_access_key(&self.config.minio_secret_key)
                .with_allow_http(self.config.minio_allow_http)
                .with_virtual_hosted_style_request(false)
                .build()?,
        );
        buckets.insert(bucket.to_owned(), Arc::clone(&store));
        Ok(store)
    }
}

#[async_trait]
impl SchemaSource for ObjectStoreSchemas {
    async fn fetch(&self, reference: &ObjectRef) -> anyhow::Result<Vec<u8>> {
        let store = self.bucket(reference.bucket()).await?;
        let bytes = store
            .get(&Path::parse(reference.object_key())?)
            .await?
            .bytes()
            .await?;
        Ok(bytes.to_vec())
    }
}

/// Schemas held in memory, keyed by bucket and object key. For tests and
/// tools that already hold the exact bytes a descriptor pins.
#[derive(Default)]
pub struct MemorySchemas(BTreeMap<(String, String), Vec<u8>>);

impl MemorySchemas {
    pub fn with(mut self, reference: &ObjectRef, bytes: impl Into<Vec<u8>>) -> Self {
        self.0.insert(
            (
                reference.bucket().to_owned(),
                reference.object_key().to_owned(),
            ),
            bytes.into(),
        );
        self
    }
}

#[async_trait]
impl SchemaSource for MemorySchemas {
    async fn fetch(&self, reference: &ObjectRef) -> anyhow::Result<Vec<u8>> {
        self.0
            .get(&(
                reference.bucket().to_owned(),
                reference.object_key().to_owned(),
            ))
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("schema `{}` is not stored", reference.object_key()))
    }
}

/// A Draft 2020-12 schema that accepts any JSON object, and a reference
/// pinning its exact bytes. For tests and fixtures whose subject is not the
/// configuration itself.
#[doc(hidden)]
pub fn object_schema_fixture(bucket: &str, key: &str) -> anyhow::Result<(ObjectRef, Vec<u8>)> {
    let bytes = serde_json::to_vec(&serde_json::json!({
        "$schema": valle_core::config_schema::DRAFT_2020_12,
        "type": "object"
    }))?;
    let reference = ObjectRef::immutable(
        "primary",
        bucket,
        key,
        valle_core::objects::ContentDigest::blake3(blake3::hash(&bytes).to_hex().to_string())?,
        bytes.len() as u64,
        valle_core::services::SERVICE_CONFIGURATION_SCHEMA_MEDIA_TYPE,
    )?;
    Ok((reference, bytes))
}

/// Installed when nothing can fetch schemas. Native services then fail closed.
pub struct NoSchemas;

#[async_trait]
impl SchemaSource for NoSchemas {
    async fn fetch(&self, reference: &ObjectRef) -> anyhow::Result<Vec<u8>> {
        anyhow::bail!(
            "no configuration schema source is installed; cannot verify `{}`",
            reference.object_key()
        )
    }
}

/// Validates every native runner's rendered configuration against the schema
/// its descriptor pins. Called after `attach_native_services` and before
/// anything is sealed or published.
pub async fn validate_native_configurations(
    deployments: &[DeploymentPlan],
    source: &dyn SchemaSource,
) -> anyhow::Result<()> {
    let mut compiled: BTreeMap<String, Arc<ConfigurationSchema>> = BTreeMap::new();
    for deployment in deployments {
        for runner in &deployment.runners {
            let Some(native) = runner
                .service
                .as_ref()
                .and_then(|service| service.native.as_ref())
            else {
                continue;
            };
            let reference = &native.descriptor.configuration_schema;
            let key = format!("{}/{}", reference.bucket(), reference.object_key());
            let schema = match compiled.get(&key) {
                Some(schema) => Arc::clone(schema),
                None => {
                    let bytes = source.fetch(reference).await.map_err(|error| {
                        anyhow::anyhow!(
                            "service `{}` in world `{}`: configuration schema unavailable: {error}",
                            runner.plan.tram_id,
                            deployment.world_id
                        )
                    })?;
                    let schema =
                        Arc::new(ConfigurationSchema::from_pinned_bytes(reference, &bytes)?);
                    compiled.insert(key, Arc::clone(&schema));
                    schema
                }
            };
            schema.validate(&native.configuration).map_err(|error| {
                anyhow::anyhow!(
                    "service `{}` in world `{}`: {error}",
                    runner.plan.tram_id,
                    deployment.world_id
                )
            })?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use serde_json::json;
    use valang::{CompileOptions, LanguageProfile};
    use valle_core::{
        components::{
            ComponentCatalog, ComponentCatalogKind, ComponentExecutionMode, ComponentId,
            ComponentVersion, ContractId,
        },
        objects::ContentDigest,
        services::{
            NativeServiceDescriptor, OciImageReference, SERVICE_CONFIGURATION_SCHEMA_MEDIA_TYPE,
            ServiceHttpEndpoint, ServiceStartup,
        },
    };

    use super::*;
    use crate::deploy::actuate::Deployer;

    fn config() -> DeploymentConfig {
        DeploymentConfig {
            worker_image: "valle/vworker:test".into(),
            plan_bucket: "valle-plans".into(),
            minio_endpoint: "http://unused".into(),
            minio_region: "us-east-1".into(),
            minio_access_key: "development".into(),
            minio_secret_key: "development".into(),
            minio_allow_http: true,
        }
    }

    /// A trimmed RF-shaped schema: keyed bindings, numeric arrays, decimal
    /// gains, and the Valled-owned envelope fields.
    fn schema_bytes() -> Vec<u8> {
        serde_json::to_vec(&json!({
            "$schema": valle_core::config_schema::DRAFT_2020_12,
            "type": "object",
            "required": ["schema_version", "deployment_id", "service_id", "runtime", "progress", "bindings"],
            "additionalProperties": false,
            "properties": {
                "schema_version": {"const": 1},
                "deployment_id": {"type": "string"},
                "service_id": {"type": "string"},
                "runtime": {"type": "object"},
                "progress": {"type": "object"},
                "bindings": {
                    "type": "object",
                    "minProperties": 1,
                    "additionalProperties": {
                        "type": "object",
                        "required": ["minimum_hz", "sample_rates_hz", "gains_db"],
                        "additionalProperties": false,
                        "properties": {
                            "minimum_hz": {"type": "number", "exclusiveMinimum": 0},
                            "sample_rates_hz": {"type": "array", "minItems": 1, "items": {"type": "number", "minimum": 1000}},
                            "gains_db": {"type": "object", "additionalProperties": {"type": "number", "minimum": 0, "maximum": 80}}
                        }
                    }
                }
            }
        }))
        .unwrap()
    }

    fn reference(bytes: &[u8]) -> ObjectRef {
        ObjectRef::immutable(
            "primary",
            "valle-components",
            "schemas/receiver/0.1.0.json",
            ContentDigest::blake3(blake3::hash(bytes).to_hex().to_string()).unwrap(),
            bytes.len() as u64,
            SERVICE_CONFIGURATION_SCHEMA_MEDIA_TYPE,
        )
        .unwrap()
    }

    fn descriptor() -> NativeServiceDescriptor {
        let accepts = BTreeSet::from([ContractId::declared("rf.capture-request.v1").unwrap()]);
        let emits = BTreeSet::from([ContractId::declared("rf.capture.v1").unwrap()]);
        NativeServiceDescriptor {
            runtime_service_id: None,
            service_id: ComponentId::declared("sact.receiver").unwrap(),
            version: ComponentVersion::declared("0.1.0").unwrap(),
            image: OciImageReference::pinned(
                "localhost:5000/receiver",
                ContentDigest::sha256("b".repeat(64)).unwrap(),
            )
            .unwrap(),
            startup: ServiceStartup {
                executable: "receiver".into(),
                arguments: vec!["serve".into()],
            },
            http: ServiceHttpEndpoint {
                port: 8087,
                liveness_path: "/health/live".into(),
                readiness_path: "/health/ready".into(),
            },
            configuration_schema: reference(&schema_bytes()),
            required_resources: BTreeSet::new(),
            accepts: accepts.clone(),
            emits: emits.clone(),
            catalog: ComponentCatalog::minimal(
                "catalog/receiver",
                "Receiver",
                "Bounded acquisition.",
                ComponentCatalogKind::Service,
                ComponentExecutionMode::Resident,
                "acquisition",
                "sact",
                &accepts,
                &emits,
            ),
        }
    }

    fn manifest(with: &str) -> valang::ValangManifest {
        valang::compile(
            &format!(
                "system receiver {{\n version: 0.1.0\n uses: sact.receiver@0.1.0\n lane: service\n \
                 reads: [rf.capture-request.v1]\n writes: [rf.capture.v1]\n with: {with}\n}}\n\
                 world rf {{ version: 1.0.0\n systems: [receiver@0.1.0] }}\n"
            ),
            CompileOptions::system(LanguageProfile::Valle),
        )
        .unwrap()
    }

    fn deployer(plans: Arc<object_store::memory::InMemory>, bytes: Vec<u8>) -> Deployer {
        Deployer::with_store(config(), plans)
            .with_native_services(vec![descriptor()])
            .with_schema_source(Arc::new(
                MemorySchemas::default().with(&reference(&schema_bytes()), bytes),
            ))
    }

    async fn published(plans: &object_store::memory::InMemory) -> usize {
        use futures_util::StreamExt as _;
        object_store::ObjectStore::list(plans, None)
            .collect::<Vec<_>>()
            .await
            .len()
    }

    #[tokio::test]
    async fn nested_numeric_and_decimal_settings_reach_service_json_exactly() {
        let plans = Arc::new(object_store::memory::InMemory::new());
        let deployments = deployer(plans.clone(), schema_bytes())
            .deploy(
                "manifest",
                &manifest(
                    "{ bindings: { lab_1: { minimum_hz: 88000000.5, sample_rates_hz: [2048000, 2400000.5], gains_db: { lna: 16.5, vga: 20 } } } }",
                ),
            )
            .await
            .unwrap();
        let native = deployments[0].runners[0]
            .service
            .as_ref()
            .and_then(|service| service.native.as_ref())
            .unwrap();
        assert_eq!(
            native.configuration["bindings"],
            json!({"lab_1": {
                "minimum_hz": 88000000.5,
                "sample_rates_hz": [2048000, 2400000.5],
                "gains_db": {"lna": 16.5, "vga": 20}
            }})
        );
        assert!(published(&plans).await > 0);
    }

    #[tokio::test]
    async fn service_id_is_the_system_id_unless_the_runtime_declares_its_own() {
        let mut fixed = descriptor();
        fixed.runtime_service_id = Some("receiver-runtime".into());
        for (descriptor, expected) in [(descriptor(), "receiver"), (fixed, "receiver-runtime")] {
            let plans = Arc::new(object_store::memory::InMemory::new());
            let deployments = Deployer::with_store(config(), plans)
                .with_native_services(vec![descriptor])
                .with_schema_source(Arc::new(
                    MemorySchemas::default().with(&reference(&schema_bytes()), schema_bytes()),
                ))
                .deploy("manifest", &manifest("{ bindings: { lab_1: { minimum_hz: 1, sample_rates_hz: [2048000], gains_db: { lna: 1 } } } }"))
                .await
                .unwrap();
            let native = deployments[0].runners[0]
                .service
                .as_ref()
                .and_then(|service| service.native.as_ref())
                .unwrap();
            assert_eq!(native.configuration["service_id"], json!(expected));
        }
    }

    #[tokio::test]
    async fn a_configuration_violating_its_schema_is_refused_before_publication() {
        let plans = Arc::new(object_store::memory::InMemory::new());
        let error = deployer(plans.clone(), schema_bytes())
            .deploy(
                "manifest",
                &manifest("{ bindings: { lab: { minimum_hz: 1, sample_rates_hz: [12], gains_db: { lna: 99 } } } }"),
            )
            .await
            .unwrap_err()
            .to_string();
        assert!(error.contains("/bindings/lab/sample_rates_hz/0"), "{error}");
        assert!(error.contains("/bindings/lab/gains_db/lna"), "{error}");
        assert_eq!(published(&plans).await, 0);
    }

    #[tokio::test]
    async fn a_schema_that_does_not_match_its_pin_is_refused() {
        let plans = Arc::new(object_store::memory::InMemory::new());
        let mut tampered = schema_bytes();
        let last = tampered.len() - 1;
        tampered.insert(last, b' ');
        let error = deployer(plans.clone(), tampered)
            .deploy(
                "manifest",
                &manifest("{ bindings: { lab: { minimum_hz: 1, sample_rates_hz: [2048000], gains_db: {} } } }"),
            )
            .await
            .unwrap_err()
            .to_string();
        assert!(error.contains("pins") || error.contains("digest"), "{error}");
        assert_eq!(published(&plans).await, 0);
    }

    #[tokio::test]
    async fn without_a_schema_source_native_services_fail_closed() {
        let plans = Arc::new(object_store::memory::InMemory::new());
        let error = Deployer::with_store(config(), plans.clone())
            .with_native_services(vec![descriptor()])
            .deploy(
                "manifest",
                &manifest("{ bindings: { lab: { minimum_hz: 1, sample_rates_hz: [2048000], gains_db: {} } } }"),
            )
            .await
            .unwrap_err()
            .to_string();
        assert!(error.contains("no configuration schema source"), "{error}");
        assert_eq!(published(&plans).await, 0);
    }
}
