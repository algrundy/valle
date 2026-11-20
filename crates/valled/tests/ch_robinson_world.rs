//! The C.H. Robinson complaint world: two resident Sact services joined by one
//! explicit `document-text-v1` route, with the Vprose pattern set pinned by
//! digest as a binding input.

use std::collections::BTreeSet;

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
        ServiceHttpEndpoint, ServiceResourceKind, ServiceStartup,
    },
};
use valled::{deploy::planner, proto::deploy::DeploymentConfig};

const WORLD: &str = include_str!("../examples/ch-robinson/ch-robinson.val");
const PATTERNS: &[u8] = include_bytes!("../examples/ch-robinson/prose-patterns-v1.json");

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

fn descriptor(
    id: &str,
    port: u16,
    executable: &str,
    arguments: &[&str],
    accepts: &str,
    emits: &str,
) -> anyhow::Result<NativeServiceDescriptor> {
    let accepts = BTreeSet::from([ContractId::declared(accepts)?]);
    let emits = BTreeSet::from([ContractId::declared(emits)?]);
    Ok(NativeServiceDescriptor {
        runtime_service_id: None,
        service_id: ComponentId::declared(id)?,
        version: ComponentVersion::declared("0.2.0")?,
        image: OciImageReference::pinned(
            format!("localhost:5000/{id}"),
            ContentDigest::sha256("a".repeat(64))?,
        )?,
        startup: ServiceStartup {
            executable: executable.into(),
            arguments: arguments.iter().map(|a| (*a).to_owned()).collect(),
        },
        http: ServiceHttpEndpoint {
            port,
            liveness_path: "/health/live".into(),
            readiness_path: "/health/ready".into(),
        },
        configuration_schema: ObjectRef::immutable(
            "primary",
            "valle-components",
            format!("schemas/{id}/0.2.0/blake3/{}.json", "b".repeat(64)),
            ContentDigest::blake3("b".repeat(64))?,
            128,
            SERVICE_CONFIGURATION_SCHEMA_MEDIA_TYPE,
        )?,
        required_resources: BTreeSet::from([ServiceResourceKind::Minio]),
        accepts: accepts.clone(),
        emits: emits.clone(),
        catalog: ComponentCatalog::minimal(
            format!("catalog/{id}"),
            id,
            "C.H. Robinson complaint slice service.",
            ComponentCatalogKind::Service,
            ComponentExecutionMode::Resident,
            "extractor",
            "documents",
            &accepts,
            &emits,
        ),
    })
}

fn descriptors() -> anyhow::Result<Vec<NativeServiceDescriptor>> {
    Ok(vec![
        descriptor(
            "sact.vextract",
            8083,
            "/usr/local/bin/vextract",
            &["serve"],
            "document.pdf",
            "document-text-v1",
        )?,
        descriptor(
            "sact.vprose",
            8087,
            "python",
            &["-m", "vprose", "serve"],
            "document-text-v1",
            "prose-observations-v1",
        )?,
    ])
}

fn manifest() -> anyhow::Result<ValangManifest> {
    Ok(valang::compile(
        WORLD,
        CompileOptions::system(LanguageProfile::Valle),
    )?)
}

#[test]
fn the_complaint_world_is_two_service_runners_and_one_route() -> anyhow::Result<()> {
    let manifest = manifest()?;
    let mut deployments = planner::compile("manifest", &manifest, &config())?;
    planner::attach_native_services(&manifest, &mut deployments, &descriptors()?)?;
    assert_eq!(deployments.len(), 1);
    let deployment = &deployments[0];
    assert_eq!(deployment.world_id, "ch-robinson-complaint");
    assert_eq!(deployment.runners.len(), 2);
    for runner in &deployment.runners {
        assert_eq!(runner.plan.runtime_lane()?, RuntimeLane::Service);
        assert_eq!(runner.plan.bindings.len(), 1);
        assert_eq!(
            runner.plan.bindings[0].component_type,
            ComponentType::Service
        );
    }
    let vextract = deployment
        .runners
        .iter()
        .find(|runner| runner.plan.tram_id == "vextract")
        .unwrap();
    assert_eq!(vextract.plan.routes.len(), 1);
    let route = &vextract.plan.routes[0];
    assert_eq!(route.route_id, "text-to-prose");
    assert_eq!(route.contract.as_str(), "document-text-v1");
    assert_eq!(route.target_tram_id, "vprose");
    assert_eq!(route.target_binding_id, "vprose");
    let vprose = deployment
        .runners
        .iter()
        .find(|runner| runner.plan.tram_id == "vprose")
        .unwrap();
    assert!(vprose.plan.routes.is_empty());

    // The generated service configuration names the binding by system id,
    // carries no credential, and keeps the listener on the pod's loopback.
    let native = vextract.service.as_ref().unwrap().native.as_ref().unwrap();
    let text = &native.configuration["document_text"]["vextract"];
    assert_eq!(text["space_id"], "valle:public");
    assert_eq!(text["reader"], "poppler-pdftotext-layout-v1");
    assert_eq!(text["limits"]["maximum_pages"], 500);
    assert_eq!(
        native.configuration["runtime"]["listen_address"],
        "127.0.0.1:8083"
    );
    let native = vprose.service.as_ref().unwrap().native.as_ref().unwrap();
    assert_eq!(native.configuration["service_id"], "vprose");
    assert_eq!(native.configuration["runtime"]["maximum_in_flight"], 1);
    let rendered = serde_json::to_string(&native.configuration)?;
    for forbidden in ["secret", "access_key", "password", "http://"] {
        assert!(
            !rendered.contains(forbidden),
            "configuration contains `{forbidden}`"
        );
    }
    Ok(())
}

#[test]
fn the_pinned_pattern_set_matches_the_committed_artifact() -> anyhow::Result<()> {
    let manifest = manifest()?;
    let mut deployments = planner::compile("manifest", &manifest, &config())?;
    planner::attach_native_services(&manifest, &mut deployments, &descriptors()?)?;
    let vprose = deployments[0]
        .runners
        .iter()
        .find(|runner| runner.plan.tram_id == "vprose")
        .unwrap();
    let configuration = &vprose
        .service
        .as_ref()
        .unwrap()
        .native
        .as_ref()
        .unwrap()
        .configuration;
    let pinned: ObjectRef = serde_json::from_value(
        configuration["bindings"]["vprose"]["pinned_patterns"]["object"].clone(),
    )?;
    assert_eq!(
        configuration["bindings"]["vprose"]["pinned_patterns"]["contract"],
        "prose-patterns-v1"
    );
    assert_eq!(pinned.size_bytes(), PATTERNS.len() as u64);
    assert_eq!(
        pinned.digest().hex(),
        blake3::hash(PATTERNS).to_hex().as_str()
    );
    assert!(pinned.object_key().starts_with("prose-patterns/blake3/"));
    Ok(())
}
