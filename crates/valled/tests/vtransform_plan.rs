use std::{
    collections::BTreeSet,
    sync::{Arc, Mutex},
};

use async_trait::async_trait;
use futures_util::StreamExt as _;
use object_store::{ObjectStore, memory::InMemory};
use valang::{CompileOptions, LanguageProfile, ValangManifest};
use valle_core::{
    components::{
        ComponentCatalog, ComponentCatalogKind, ComponentExecutionMode, ComponentId, ComponentType,
        ComponentVersion, ContractId,
    },
    objects::{ContentDigest, ObjectRef},
    plans::RuntimeLane,
    services::{
        NativeServiceDescriptor, OciImageReference, SERVICE_CONFIGURATION_SCHEMA_MEDIA_TYPE,
        ServiceHttpEndpoint, ServiceResourceKind, ServiceStartup, TransformNamespace,
    },
};
use valled::{
    deploy::{
        actuate::{Deployer, TransformCatalogPreflight},
        planner,
    },
    proto::{
        deploy::DeploymentConfig,
        transform::{TransformBindingAuthority, deployment_transform_bindings},
    },
};

fn config() -> DeploymentConfig {
    DeploymentConfig {
        worker_image: "registry.local/vworker:dev".into(),
        plan_bucket: "valle-plans".into(),
        minio_endpoint: "http://unused".into(),
        minio_region: "us-east-1".into(),
        minio_access_key: "development".into(),
        minio_secret_key: "development".into(),
        minio_allow_http: true,
    }
}

fn descriptor() -> anyhow::Result<NativeServiceDescriptor> {
    let accepts = BTreeSet::from([ContractId::declared("document")?]);
    let emits = BTreeSet::from([ContractId::declared("fact-candidate-v1")?]);
    Ok(NativeServiceDescriptor {
        runtime_service_id: None,
        service_id: ComponentId::declared("valle:vtransform")?,
        version: ComponentVersion::declared("0.1.0")?,
        image: OciImageReference::pinned(
            "registry.local/valle/vtransform",
            ContentDigest::sha256("a".repeat(64))?,
        )?,
        startup: ServiceStartup {
            executable: "vtransform".into(),
            arguments: vec!["serve".into()],
        },
        http: ServiceHttpEndpoint {
            port: 8086,
            liveness_path: "/health/live".into(),
            readiness_path: "/health/ready".into(),
        },
        configuration_schema: ObjectRef::immutable(
            "primary",
            "valle-services",
            "schemas/vtransform/0.1.0/config.schema.json",
            ContentDigest::blake3("b".repeat(64))?,
            128,
            SERVICE_CONFIGURATION_SCHEMA_MEDIA_TYPE,
        )?,
        required_resources: BTreeSet::from([
            ServiceResourceKind::Clickhouse,
            ServiceResourceKind::Postgres,
        ]),
        accepts: accepts.clone(),
        emits: emits.clone(),
        catalog: ComponentCatalog::minimal(
            "catalog/vtransform",
            "Vtransform",
            "Versioned structured-data transforms.",
            ComponentCatalogKind::Service,
            ComponentExecutionMode::Resident,
            "extractor",
            "documents",
            &accepts,
            &emits,
        ),
    })
}

fn source(output_contract: &str) -> String {
    format!(
        r#"
system transform_table {{
    version: 1.0.0
    uses: valle:vtransform@0.1.0
    lane: service
    reads: [document]
    writes: [fact-candidate-v1]
    with: {{
        catalog: {{ postgres_connection_id: transform-catalog }}
        bindings: {{
            transform_table: {{
                space_id: research
                execution_scope: {{ visibility: public }}
                input_contract: document
                output_contract: {output_contract}
                source: {{ store_id: primary, bucket: valle-documents, prefix: sources }}
                clickhouse_connection_id: clickhouse-primary
                transform_namespace: {{ tenant_id: acme, space_id: research }}
            }}
        }}
    }}
}}
world investigation {{
    version: 1.0.0
    systems: [transform_table@1.0.0]
}}
"#
    )
}

fn manifest() -> anyhow::Result<ValangManifest> {
    Ok(valang::compile(
        &source("fact-candidate-v1"),
        CompileOptions::system(LanguageProfile::Valle),
    )?)
}

#[test]
fn vtransform_uses_the_existing_service_lane_and_pins_only_its_namespace() -> anyhow::Result<()> {
    let manifest = manifest()?;
    let mut deployments = planner::compile("manifest", &manifest, &config())?;
    planner::attach_native_services(&manifest, &mut deployments, &[descriptor()?])?;
    let runner = &deployments[0].runners[0];
    assert_eq!(runner.plan.runtime_lane()?, RuntimeLane::Service);
    assert_eq!(
        runner.plan.bindings[0].component_type,
        ComponentType::Service
    );
    assert!(runner.plan.systems.is_empty());
    let native = runner.service.as_ref().unwrap().native.as_ref().unwrap();
    assert_eq!(native.descriptor.service_id.as_str(), "valle:vtransform");
    assert_eq!(native.configuration["service_id"], "transform_table");
    let binding = &native.configuration["bindings"]["transform_table"];
    assert_eq!(binding["transform_namespace"]["tenant_id"], "acme");
    assert_eq!(binding["source"]["bucket"], "valle-documents");
    // The deployment pins where to look and what shape to accept — never
    // which revision runs. That is chosen per job.
    assert!(binding.get("transform").is_none());
    assert!(native.configuration.get("definitions_dir").is_none());
    assert_eq!(
        native.configuration["catalog"]["postgres_connection_id"],
        "transform-catalog"
    );
    assert_eq!(
        native.configuration["runtime"]["listen_address"],
        "127.0.0.1:8086"
    );
    assert_eq!(
        native.descriptor.required_resources,
        BTreeSet::from([
            ServiceResourceKind::Clickhouse,
            ServiceResourceKind::Postgres
        ])
    );

    let bindings = deployment_transform_bindings(&deployments[0])?;
    assert_eq!(
        bindings,
        vec![TransformBindingAuthority {
            world_id: "investigation".into(),
            runner_id: "transform_table".into(),
            binding_id: "transform_table".into(),
            namespace: TransformNamespace {
                tenant_id: "acme".into(),
                space_id: "research".into(),
            },
            input_contract: ContractId::declared("document")?,
            output_contract: ContractId::declared("fact-candidate-v1")?,
            requires_provenance: false,
        }]
    );
    Ok(())
}

#[test]
fn a_missing_or_incompatible_vtransform_descriptor_still_fails_attachment() -> anyhow::Result<()> {
    let manifest = manifest()?;
    let mut deployments = planner::compile("manifest", &manifest, &config())?;
    let error = planner::attach_native_services(&manifest, &mut deployments, &[])
        .expect_err("a missing native descriptor must fail");
    assert!(error.to_string().contains("valle:vtransform"), "{error}");

    let mut wrong_version = descriptor()?;
    wrong_version.version = ComponentVersion::declared("0.2.0")?;
    assert!(
        planner::attach_native_services(&manifest, &mut deployments, &[wrong_version]).is_err()
    );

    let mut wrong_contracts = descriptor()?;
    wrong_contracts.emits = BTreeSet::from([ContractId::declared("other")?]);
    wrong_contracts.catalog = ComponentCatalog::minimal(
        "catalog/vtransform",
        "Vtransform",
        "Versioned structured-data transforms.",
        ComponentCatalogKind::Service,
        ComponentExecutionMode::Resident,
        "extractor",
        "documents",
        &wrong_contracts.accepts.clone(),
        &wrong_contracts.emits.clone(),
    );
    assert!(
        planner::attach_native_services(&manifest, &mut deployments, &[wrong_contracts]).is_err()
    );
    Ok(())
}

#[test]
fn a_binding_contract_the_service_does_not_declare_is_not_authorizable() -> anyhow::Result<()> {
    // The binding asks the catalog for an output the descriptor never emits.
    let manifest = valang::compile(
        &source("something-else"),
        CompileOptions::system(LanguageProfile::Valle),
    )?;
    let mut deployments = planner::compile("manifest", &manifest, &config())?;
    planner::attach_native_services(&manifest, &mut deployments, &[descriptor()?])?;
    assert!(deployment_transform_bindings(&deployments[0]).is_err());
    Ok(())
}

#[derive(Default)]
struct FakeCatalog {
    compatible: bool,
    checked: Mutex<Vec<TransformBindingAuthority>>,
}

#[async_trait]
impl TransformCatalogPreflight for FakeCatalog {
    async fn preflight(&self, bindings: &[TransformBindingAuthority]) -> anyhow::Result<()> {
        self.checked.lock().unwrap().extend_from_slice(bindings);
        anyhow::ensure!(self.compatible, "no active compatible transform");
        Ok(())
    }
}

async fn published(store: &InMemory) -> usize {
    store.list(None).count().await
}

#[tokio::test]
async fn transform_bindings_are_checked_before_anything_is_published() -> anyhow::Result<()> {
    let manifest = manifest()?;
    // This test isolates catalog preflight; satisfy the earlier schema gate
    // with real pinned fixture bytes instead of bypassing production checks.
    let (reference, bytes) = valled::deploy::schemas::object_schema_fixture(
        "valle-services",
        "schemas/transform-test.json",
    )?;
    let mut native = descriptor()?;
    native.configuration_schema = reference.clone();
    let schemas =
        Arc::new(valled::deploy::schemas::MemorySchemas::default().with(&reference, bytes));

    // No catalog configured at all.
    let store = Arc::new(InMemory::new());
    let deployer = Deployer::with_store(config(), store.clone())
        .with_native_services(vec![native.clone()])
        .with_schema_source(schemas.clone());
    let error = deployer.deploy("manifest", &manifest).await.unwrap_err();
    assert!(
        error.to_string().contains("no transform catalog"),
        "{error}"
    );
    assert_eq!(published(&store).await, 0);

    // A catalog with nothing active and compatible in the namespace.
    let catalog = Arc::new(FakeCatalog::default());
    let deployer = Deployer::with_store(config(), store.clone())
        .with_native_services(vec![native.clone()])
        .with_schema_source(schemas.clone())
        .with_transform_catalog(catalog.clone());
    let error = deployer.deploy("manifest", &manifest).await.unwrap_err();
    assert!(
        error.to_string().contains("no active compatible"),
        "{error}"
    );
    assert_eq!(published(&store).await, 0);
    assert_eq!(catalog.checked.lock().unwrap().len(), 1);

    // A compatible catalog lets planning continue to the next gate (here,
    // credential sealing), still before any plan is published.
    let catalog = Arc::new(FakeCatalog {
        compatible: true,
        ..FakeCatalog::default()
    });
    let deployer = Deployer::with_store(config(), store.clone())
        .with_native_services(vec![native.clone()])
        .with_schema_source(schemas.clone())
        .with_transform_catalog(catalog);
    let error = deployer.deploy("manifest", &manifest).await.unwrap_err();
    assert!(error.to_string().contains("credentials"), "{error}");
    assert_eq!(published(&store).await, 0);
    Ok(())
}
