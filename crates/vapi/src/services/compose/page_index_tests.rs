//! Page indexing is an explicit, per-producer opt-in that travels from the
//! template through the saved composition into the deployed workflow plan.

use std::collections::BTreeSet;

use prost_types::{Value, value::Kind};
use valle_core::{
    components::{
        ComponentCatalog, ComponentCatalogKind, ComponentExecutionMode, ComponentId,
        ComponentVersion, ContractId,
    },
    objects::{ContentDigest, ObjectRef},
    services::{
        NativeServiceDescriptor, OciImageReference, SERVICE_CONFIGURATION_SCHEMA_MEDIA_TYPE,
        ServiceHttpEndpoint, ServiceResourceKind, ServiceStartup,
    },
    workflow::{PageIndexPin, WorkflowPlan},
};
use valled::{
    data::pgsql::postgres::PostgresRepository, deploy::planner, proto::deploy::DeploymentConfig,
    service::workflow::build_workflow_plan,
};

use crate::{
    catalog::{self, ComponentMap},
    packs::PackRegistry,
    proto::{Composition, Diagnostic},
    services::compose::{
        aux::PAGE_INDEX_SETTING, lower::lower_with_components, templates,
        validation::composition::validate_composition,
    },
};

fn descriptor(
    id: &str,
    version: &str,
    accepts: &[&str],
    emits: &[&str],
) -> NativeServiceDescriptor {
    let set = |contracts: &[&str]| {
        contracts
            .iter()
            .map(|contract| ContractId::declared(*contract).unwrap())
            .collect::<BTreeSet<_>>()
    };
    let (accepts, emits) = (set(accepts), set(emits));
    NativeServiceDescriptor {
        runtime_service_id: None,
        service_id: ComponentId::declared(id).unwrap(),
        version: ComponentVersion::declared(version).unwrap(),
        image: OciImageReference::pinned(
            format!("localhost:5000/{id}"),
            ContentDigest::sha256("a".repeat(64)).unwrap(),
        )
        .unwrap(),
        startup: ServiceStartup {
            executable: "service".into(),
            arguments: vec!["serve".into()],
        },
        http: ServiceHttpEndpoint {
            port: 8083,
            liveness_path: "/health/live".into(),
            readiness_path: "/health/ready".into(),
        },
        configuration_schema: ObjectRef::immutable(
            "primary",
            "valle-components",
            format!("schemas/{id}/{version}/blake3/{}.json", "b".repeat(64)),
            ContentDigest::blake3("b".repeat(64)).unwrap(),
            128,
            SERVICE_CONFIGURATION_SCHEMA_MEDIA_TYPE,
        )
        .unwrap(),
        required_resources: [ServiceResourceKind::Minio].into_iter().collect(),
        accepts: accepts.clone(),
        emits: emits.clone(),
        catalog: ComponentCatalog::minimal(
            format!("catalog/{}", id.trim_start_matches("sact.")),
            id,
            "Investigation pack service.",
            ComponentCatalogKind::Service,
            ComponentExecutionMode::Resident,
            "acquisition",
            "documents",
            &accepts,
            &emits,
        ),
    }
}

fn descriptors() -> Vec<NativeServiceDescriptor> {
    vec![
        descriptor(
            "sact.vhttp",
            "0.1.0",
            &["target-job-v1"],
            &["target-capture-v1", "document.pdf"],
        ),
        descriptor(
            "sact.vextract",
            "0.2.0",
            &["document.pdf"],
            &["document-text-v1"],
        ),
    ]
}

fn texas() -> (Composition, ComponentMap) {
    let registry = PackRegistry::built_in(&descriptors()).unwrap();
    let template = registry
        .template("investigation", "texas-filing-pdf")
        .unwrap();
    let instance = template.instantiate(&Default::default(), None).unwrap();
    let components = registry.native_releases().clone();
    let composition = templates::composition_of(
        &instance,
        template,
        None,
        &components,
        "investigation-texas",
        "texas-filing",
        "Texas filing",
    );
    (composition, components)
}

fn set_page_index(composition: &mut Composition, symbol_id: &str, value: Option<Value>) {
    let symbol = composition
        .symbols
        .iter_mut()
        .find(|symbol| symbol.id == symbol_id)
        .unwrap();
    let fields = &mut symbol.settings.get_or_insert_with(Default::default).fields;
    match value {
        Some(value) => fields.insert(PAGE_INDEX_SETTING.into(), value),
        None => fields.remove(PAGE_INDEX_SETTING),
    };
}

fn output(port: &str) -> Value {
    Value {
        kind: Some(Kind::StructValue(prost_types::Struct {
            fields: [(
                "output".to_owned(),
                Value {
                    kind: Some(Kind::StringValue(port.into())),
                },
            )]
            .into(),
        })),
    }
}

fn page_index_problems(composition: &Composition, components: &ComponentMap) -> Vec<Diagnostic> {
    validate_composition(composition, components)
        .into_iter()
        .filter(|diagnostic| diagnostic.code == "invalid_page_index")
        .collect()
}

/// Lowers, compiles, plans, and pins the composition as Valled would deploy it.
async fn deployed_plan(
    composition: &Composition,
    components: &ComponentMap,
) -> anyhow::Result<WorkflowPlan> {
    let lowering = lower_with_components(composition, components)
        .map_err(|problem| anyhow::anyhow!(problem.message))?;
    let manifest = valang::compile(&lowering.source, catalog::compile_options())?;
    let config = DeploymentConfig {
        worker_image: "registry.local/vworker:dev".into(),
        plan_bucket: "valle-plans".into(),
        minio_endpoint: "http://unused".into(),
        minio_region: "us-east-1".into(),
        minio_access_key: "development".into(),
        minio_secret_key: "development".into(),
        minio_allow_http: true,
    };
    let mut deployments = planner::compile("manifest", &manifest, &config)?;
    planner::attach_native_services(&manifest, &mut deployments, &descriptors())?;
    let deployment = deployments
        .iter()
        .find(|deployment| deployment.world_id == lowering.world_id)
        .unwrap();
    // Native-service routes never consult the release table.
    let repository =
        PostgresRepository::new(sqlx::PgPool::connect_lazy("postgres://localhost/unused")?);
    build_workflow_plan(&repository, deployment)
        .await?
        .ok_or_else(|| anyhow::anyhow!("routed deployment has a workflow plan"))
}

#[tokio::test]
async fn the_texas_plan_pins_vextract_text_for_indexing() {
    let (composition, components) = texas();
    assert!(page_index_problems(&composition, &components).is_empty());

    let lowering = lower_with_components(&composition, &components).unwrap();
    assert!(
        lowering.source.contains(
            "    page-index: [\n        {from: vextract, contract: document-text-v1}\n    ]\n"
        ),
        "{}",
        lowering.source
    );
    // Deployment authority, not component configuration.
    assert!(!lowering.source.contains(PAGE_INDEX_SETTING));

    let plan = deployed_plan(&composition, &components).await.unwrap();
    let vextract = plan
        .routes
        .iter()
        .find(|route| route.to_binding_id == "vextract")
        .unwrap();
    let contract = ContractId::declared("document-text-v1").unwrap();
    assert_eq!(
        plan.page_index,
        [PageIndexPin {
            binding_id: "vextract".into(),
            tram_id: vextract.to_tram_id.clone(),
            contract: contract.clone(),
        }]
    );
    assert!(plan.indexes(&vextract.to_tram_id, "vextract", &contract));
    assert!(!plan.indexes(&vextract.from_tram_id, "vhttp", &contract));

    // The pin survives the plan's wire form.
    let wire = serde_json::to_string(&plan).unwrap();
    assert_eq!(serde_json::from_str::<WorkflowPlan>(&wire).unwrap(), plan);
}

#[tokio::test]
async fn a_composition_saved_before_the_option_loads_and_indexes_nothing() {
    let (mut composition, components) = texas();
    set_page_index(&mut composition, "vextract", None);
    assert!(page_index_problems(&composition, &components).is_empty());
    let lowering = lower_with_components(&composition, &components).unwrap();
    assert!(!lowering.source.contains("page-index"));

    let plan = deployed_plan(&composition, &components).await.unwrap();
    assert!(plan.page_index.is_empty());
    // Off is omitted, so the pinned plan bytes are what they were before.
    assert!(!serde_json::to_string(&plan).unwrap().contains("page_index"));

    // A plan pinned before the field existed still deserializes, as "off".
    let mut older = serde_json::to_value(&plan).unwrap();
    older.as_object_mut().unwrap().remove("page_index");
    let older: WorkflowPlan = serde_json::from_value(older).unwrap();
    older.validate().unwrap();
    assert!(older.page_index.is_empty());
}

#[tokio::test]
async fn an_invalid_output_selection_fails_validation() {
    let (composition, components) = texas();

    // No such output on Vextract.
    let mut missing = composition.clone();
    set_page_index(&mut missing, "vextract", Some(output("document-text-v2")));
    let problems = page_index_problems(&missing, &components);
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert!(problems[0].message.contains("no output `document-text-v2`"));
    assert!(lower_with_components(&missing, &components).is_err());

    // A real output, but not page text.
    let mut wrong_contract = composition.clone();
    set_page_index(&mut wrong_contract, "vhttp", Some(output("document.pdf")));
    let problems = page_index_problems(&wrong_contract, &components);
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert!(problems[0].message.contains("only `document-text-v1`"));

    // Not an `{output}` object.
    let mut malformed = composition;
    set_page_index(
        &mut malformed,
        "vextract",
        Some(Value {
            kind: Some(Kind::BoolValue(true)),
        }),
    );
    assert_eq!(page_index_problems(&malformed, &components).len(), 1);
}
