//! The public PDF acquisition world: Vhttp publishes a verified PDF beside its
//! capture record, explicit routes carry only the PDF to Vextract and its text
//! to Vprose, and the prose route into the fact service names its definition.

use std::collections::BTreeSet;

use valang::{CompileOptions, LanguageProfile, ValangManifest};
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
};
use valled::{deploy::planner, proto::deploy::DeploymentConfig};

const WORLD: &str = include_str!("../examples/pdf-acquisition/pdf-acquisition.val");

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
    version: &str,
    port: u16,
    accepts: &[&str],
    emits: &[&str],
    resources: &[ServiceResourceKind],
) -> anyhow::Result<NativeServiceDescriptor> {
    let accepts = accepts
        .iter()
        .map(|contract| ContractId::declared(*contract))
        .collect::<Result<BTreeSet<_>, _>>()?;
    let emits = emits
        .iter()
        .map(|contract| ContractId::declared(*contract))
        .collect::<Result<BTreeSet<_>, _>>()?;
    Ok(NativeServiceDescriptor {
        runtime_service_id: None,
        service_id: ComponentId::declared(id)?,
        version: ComponentVersion::declared(version)?,
        image: OciImageReference::pinned(
            format!("localhost:5000/{id}"),
            ContentDigest::sha256("a".repeat(64))?,
        )?,
        startup: ServiceStartup {
            executable: "service".into(),
            arguments: vec!["serve".into()],
        },
        http: ServiceHttpEndpoint {
            port,
            liveness_path: "/health/live".into(),
            readiness_path: "/health/ready".into(),
        },
        configuration_schema: ObjectRef::immutable(
            "primary",
            "valle-components",
            format!("schemas/{id}/{version}/blake3/{}.json", "b".repeat(64)),
            ContentDigest::blake3("b".repeat(64))?,
            128,
            SERVICE_CONFIGURATION_SCHEMA_MEDIA_TYPE,
        )?,
        required_resources: resources.iter().copied().collect(),
        accepts: accepts.clone(),
        emits: emits.clone(),
        catalog: ComponentCatalog::minimal(
            format!("catalog/{id}"),
            id,
            "PDF acquisition slice service.",
            ComponentCatalogKind::Service,
            ComponentExecutionMode::Resident,
            "acquisition",
            "documents",
            &accepts,
            &emits,
        ),
    })
}

fn descriptors() -> anyhow::Result<Vec<NativeServiceDescriptor>> {
    use ServiceResourceKind::{HttpTarget, Minio, Postgres};
    Ok(vec![
        descriptor(
            "sact.vhttp",
            "0.1.0",
            8083,
            &["target-job-v1"],
            &["target-capture-v1", "document.pdf"],
            &[Minio, HttpTarget],
        )?,
        descriptor(
            "sact.vextract",
            "0.2.0",
            8083,
            &["document.pdf"],
            &["document-text-v1"],
            &[Minio],
        )?,
        descriptor(
            "sact.vprose",
            "0.2.0",
            8087,
            &["document-text-v1"],
            &["prose-observations-v1"],
            &[Minio],
        )?,
        descriptor(
            "valle:vtransform",
            "0.1.0",
            8086,
            &["prose-observations-v1"],
            &["fact-assertions-v1"],
            &[Minio, Postgres],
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
fn only_the_verified_pdf_is_routed_to_extraction() -> anyhow::Result<()> {
    let manifest = manifest()?;
    let mut deployments = planner::compile("manifest", &manifest, &config())?;
    planner::attach_native_services(&manifest, &mut deployments, &descriptors()?)?;
    let deployment = &deployments[0];
    assert_eq!(deployment.world_id, "pdf-acquisition");
    assert_eq!(deployment.runners.len(), 4);
    let runner = |id: &str| {
        deployment
            .runners
            .iter()
            .find(|runner| runner.plan.tram_id == id)
            .unwrap()
    };

    let vhttp = runner("vhttp");
    let binding = &vhttp.plan.bindings[0];
    assert_eq!(
        binding.emits,
        BTreeSet::from([
            ContractId::declared("target-capture-v1")?,
            ContractId::declared("document.pdf")?
        ])
    );
    assert_eq!(vhttp.plan.routes.len(), 1);
    let route = &vhttp.plan.routes[0];
    assert_eq!(route.route_id, "pdf-to-text");
    assert_eq!(route.contract.as_str(), "document.pdf");
    assert_eq!(route.target_tram_id, "vextract");
    assert_eq!(runner("vextract").plan.routes[0].route_id, "text-to-prose");
    assert_eq!(runner("vextract").plan.routes[0].transform_id, None);
    let facts = &runner("vprose").plan.routes;
    assert_eq!(facts.len(), 1);
    assert_eq!(facts[0].route_id, "prose-to-facts");
    assert_eq!(facts[0].target_tram_id, "document_facts");
    assert_eq!(
        facts[0].transform_id.as_deref(),
        Some("document-mentions-usdot")
    );
    assert!(runner("document_facts").plan.routes.is_empty());

    // The origin and any credential stay in the sealed `govinfo` resource;
    // the plan carries only the path policy and limits.
    let native = vhttp.service.as_ref().unwrap().native.as_ref().unwrap();
    let configuration = &native.configuration;
    assert_eq!(configuration["service_id"], "vhttp");
    let rendered = &configuration["bindings"]["vhttp"];
    assert_eq!(rendered["target_connection_id"], "govinfo");
    assert_eq!(rendered["document_pdf"]["output_contract"], "document.pdf");
    assert_eq!(rendered["document_pdf"]["output_prefix"], "sources");
    let text = serde_json::to_string(configuration)?;
    for forbidden in ["govinfo.gov", "https://", "http://", "secret", "password"] {
        assert!(
            !text.contains(forbidden),
            "configuration contains `{forbidden}`"
        );
    }
    // The published PDF lands inside Vextract's input scope.
    let extract = &runner("vextract")
        .service
        .as_ref()
        .unwrap()
        .native
        .as_ref()
        .unwrap()
        .configuration["document_text"]["vextract"]["input"];
    assert_eq!(extract["bucket"], rendered["bucket"]);
    assert_eq!(extract["prefix"], rendered["document_pdf"]["output_prefix"]);

    if std::env::var_os("VALLE_PRINT_VHTTP_CONFIG").is_some() {
        println!("VHTTP_CONFIG={text}");
    }
    Ok(())
}

fn with_page_index(entries: &str) -> anyhow::Result<ValangManifest> {
    let source = WORLD.replacen(
        "    routes: [\n",
        &format!("    page-index: [{entries}]\n    routes: [\n"),
        1,
    );
    Ok(valang::compile(
        &source,
        CompileOptions::system(LanguageProfile::Valle),
    )?)
}

#[test]
fn page_index_is_off_unless_the_world_pins_a_producer_output() -> anyhow::Result<()> {
    let plan = |manifest: &ValangManifest| -> anyhow::Result<Vec<_>> {
        let mut deployments = planner::compile("manifest", manifest, &config())?;
        planner::attach_native_services(manifest, &mut deployments, &descriptors()?)?;
        Ok(deployments[0]
            .runners
            .iter()
            .flat_map(|runner| {
                runner.plan.page_index.iter().map(|pin| {
                    (
                        runner.plan.tram_id.clone(),
                        pin.binding_id.clone(),
                        pin.contract.as_str().to_owned(),
                    )
                })
            })
            .collect())
    };

    let plain = manifest()?;
    assert!(plain.worlds[0].page_index.is_empty());
    assert!(plan(&plain)?.is_empty());

    let pinned = with_page_index("{from: vextract, contract: document-text-v1}")?;
    assert_ne!(pinned.worlds[0].digest, plain.worlds[0].digest);
    assert_eq!(
        plan(&pinned)?,
        [(
            "vextract".to_owned(),
            "vextract".to_owned(),
            "document-text-v1".to_owned()
        )]
    );

    // Only page text can be selected, from a bound system that writes it.
    let error = with_page_index("{from: vhttp, contract: document.pdf}").unwrap_err();
    assert!(
        error.to_string().contains("only `document-text-v1`"),
        "{error}"
    );
    let error = plan(&with_page_index(
        "{from: vprose, contract: document-text-v1}",
    )?)
    .unwrap_err();
    assert!(error.to_string().contains("does not write"), "{error}");
    let error = plan(&with_page_index(
        "{from: missing, contract: document-text-v1}",
    )?)
    .unwrap_err();
    assert!(error.to_string().contains("does not bind"), "{error}");
    Ok(())
}
