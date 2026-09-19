use std::collections::BTreeSet;

use valang::{CompileOptions, LanguageProfile};
use valle_core::{
    components::{
        AbiVersion, ComponentDescriptor, ComponentId, ComponentVersion, ContractId, HostCapability,
        WIT_CONTRACT_MEDIA_TYPE,
    },
    objects::{ContentDigest, ObjectRef},
    plans::{ComponentBinding, InputTransport, RouteDelivery, RuntimeLane},
};
use valled::{deploy::planner, proto::deploy::DeploymentConfig};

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

#[test]
fn compatible_systems_share_one_runner_and_keep_ecs_queries() -> anyhow::Result<()> {
    let source = r#"
system first {
 version: 1.0.0
 uses: valle:first@1.0.0
 match: {
     all: [raw]
     changed: [raw]
 }
 reads: [raw]
 writes: [normalized]
 run-on: documents
}
system second {
 version: 1.0.0
 uses: valle:second@1.0.0
 match: {
     all: [normalized]
 }
 reads: [normalized]
 writes: [candidate]
 run-on: documents
}
world demo {
 version: 1.0.0
 systems: [first@1.0.0, second@1.0.0]
}
"#;
    let manifest = valang::compile(source, CompileOptions::system(LanguageProfile::Valle))?;
    let deployments = planner::compile("digest", &manifest, &config())?;
    let runner = &deployments[0].runners[0];
    assert_eq!(deployments[0].runners.len(), 1);
    assert_eq!(runner.plan.bindings.len(), 2);
    assert_eq!(runner.plan.systems.len(), 2);
    assert!(
        runner.plan.systems[0]
            .query
            .changed
            .iter()
            .any(|id| id.as_str() == "raw")
    );
    assert!(matches!(
        &runner.plan.transport.input,
        InputTransport::Nats { subject, .. }
            if subject == &format!(
                "valle.deployments.{}.runners.documents.runs",
                deployments[0].deployment_id.simple()
            )
    ));
    Ok(())
}

#[test]
fn services_get_independent_resident_runners() -> anyhow::Result<()> {
    let source = r#"
system compile-facts {
 version: 1.0.0
 uses: valle:fact-compiler@1.0.0
 match: { all: [records] }
 reads: [records]
 writes: [facts]
 run-on: facts
}
system fact-store {
 version: 1.0.0
 uses: valle:fact-store@1.0.0
 lane: service
 reads: [facts]
 run-on: facts
 with: {
     connection-profile: facts-primary
     batch-size: 5000
 }
}
world demo {
 version: 1.0.0
 systems: [compile-facts@1.0.0, fact-store@1.0.0]
}
"#;
    let manifest = valang::compile(source, CompileOptions::system(LanguageProfile::Valle))?;
    let deployments = planner::compile("digest", &manifest, &config())?;
    let runners = &deployments[0].runners;

    assert_eq!(runners.len(), 2);
    let service = runners
        .iter()
        .find(|runner| runner.plan.tram_id == "fact-store")
        .expect("service owns a runner named for its installation");
    assert_eq!(service.plan.runtime_lane()?, RuntimeLane::Service);
    assert_eq!(
        service
            .service
            .as_ref()
            .map(|config| config.service_id.as_str()),
        Some("fact-store")
    );
    assert!(service.plan.systems.is_empty());
    assert_eq!(
        service.plan.bindings[0].component_type,
        valle_core::components::ComponentType::Service
    );
    assert_eq!(
        service.plan.bindings[0]
            .configuration
            .get("connection-profile")
            .map(String::as_str),
        Some("facts-primary")
    );
    assert_eq!(
        service.plan.bindings[0]
            .configuration
            .get("batch-size")
            .map(String::as_str),
        Some("5000")
    );
    assert!(service.plan.bindings[0].emits.is_empty());
    Ok(())
}

#[test]
fn typed_system_configuration_is_pinned_to_the_binding() -> anyhow::Result<()> {
    let binding = only_binding(
        r#"
system extract {
 version: 1.0.0
 uses: valle:extractor@1.0.0
 match: { all: [document] }
 reads: [document]
 writes: [records]
 with: {
     strict: true
     delimiter: "|"
     columns: [cik, name]
     aliases: { company: name }
 }
}
world demo { version: 1.0.0
 systems: [extract@1.0.0] }
"#,
    )?;

    assert_eq!(binding.configuration.get("strict").unwrap(), "true");
    assert_eq!(binding.configuration.get("delimiter").unwrap(), "|");
    assert_eq!(
        binding.configuration.get("columns").unwrap(),
        r#"["cik","name"]"#
    );
    assert_eq!(
        binding.configuration.get("aliases").unwrap(),
        r#"{"company":"name"}"#
    );
    Ok(())
}

#[test]
fn runtime_policy_never_reaches_component_configuration() -> anyhow::Result<()> {
    let binding = only_binding(
        r#"
system extract {
 version: 1.0.0
 uses: valle:extractor@1.0.0
 match: { all: [document] }
 reads: [document]
 writes: [records]
 with: {
     delimiter: "|"
 }
 runtime: {
     concurrency: 5
     replicas: {
         baseline: 3
         elasticity: { down: 1, up: 1 }
     }
 }
}
world demo { version: 1.0.0
 systems: [extract@1.0.0] }
"#,
    )?;

    // Component `with` values still reach the Wasm invocation payload...
    assert_eq!(binding.configuration.get("delimiter").unwrap(), "|");
    // ...but deployment/scaling policy is Valled's concern, never the
    // component's — none of these keys (nor a generic `runtime`/`replicas`
    // key) may appear in the invocation configuration.
    assert!(binding.configuration.get("concurrency").is_none());
    assert!(binding.configuration.get("baseline").is_none());
    assert!(binding.configuration.get("replicas").is_none());
    assert!(binding.configuration.get("runtime").is_none());
    assert_eq!(binding.configuration.len(), 1);
    Ok(())
}

#[test]
fn creates_one_deployment_for_each_world() -> anyhow::Result<()> {
    let source = r#"
system run-shared {
 version: 1.0.0
 uses: valle:shared-system@1.0.0
 match: {
     all: [shared]
 }
 reads: [shared]
 writes: [shared]
}
world alpha { version: 1.0.0
 systems: [run-shared@1.0.0] }
world beta { version: 1.0.0
 systems: [run-shared@1.0.0] }
"#;
    let manifest = valang::compile(source, CompileOptions::system(LanguageProfile::Valle))?;
    let deployments = planner::compile("digest", &manifest, &config())?;
    assert_eq!(deployments.len(), 2);
    assert_eq!(deployments[0].world_id, "alpha");
    assert_eq!(deployments[1].world_id, "beta");
    assert_ne!(
        deployments[0].runners[0].object.object_key(),
        deployments[1].runners[0].object.object_key()
    );
    Ok(())
}

#[test]
fn database_clients_are_opt_in_and_read_only() -> anyhow::Result<()> {
    let source = r#"
system reader {
 version: 1.0.0
 uses: valle:reader@1.0.0
 match: {
     all: [request]
 }
 reads: [request]
 writes: [rows]
 with: {
     clickhouse: readonly
     postgres: none
 }
}
world analytics { version: 1.0.0
 systems: [reader@1.0.0] }
"#;
    let manifest = valang::compile(source, CompileOptions::system(LanguageProfile::Valle))?;
    let deployments = planner::compile("digest", &manifest, &config())?;
    let binding = &deployments[0].runners[0].plan.bindings[0];
    assert!(
        binding
            .capabilities
            .contains(&HostCapability::ReadClickhouse)
    );
    assert!(!binding.capabilities.contains(&HostCapability::ReadPostgres));
    Ok(())
}

// ---------------------------------------------------------------------
// Component identity: a system *installs* a signed component release.
// The installation and the release are two different names, and the
// planner must never conflate them.
// ---------------------------------------------------------------------

/// The SEC example's shape: an installation named `extract-10k` that uses the
/// release `virgil:sec-filing-extractor@1.0.0`.
const EXTRACTOR_WORLD: &str = r#"
system extract-10k {
 version: 2.3.4
 uses: virgil:sec-filing-extractor@1.0.0
 role: extractor
 match: {
     all: [sec-filing]
 }
 reads: [sec-filing]
 writes: [financial-candidate]
 run-on: documents
}
world sec-research { version: 1.0.0
 systems: [extract-10k@2.3.4] }
"#;

fn only_binding(source: &str) -> anyhow::Result<ComponentBinding> {
    let manifest = valang::compile(source, CompileOptions::system(LanguageProfile::Valle))?;
    let deployments = planner::compile("digest", &manifest, &config())?;
    Ok(deployments[0].runners[0].plan.bindings[0].clone())
}

#[test]
fn installation_identity_is_never_the_component_release_identity() -> anyhow::Result<()> {
    let binding = only_binding(EXTRACTOR_WORLD)?;

    // The binding id is the installation — what a Job names and what
    // `TramPlan::binding` resolves.
    assert_eq!(binding.id, "extract-10k");
    // The component id is the release named by `uses`.
    assert_eq!(binding.component_id.as_str(), "virgil:sec-filing-extractor");

    Ok(())
}

#[test]
fn component_version_comes_from_uses_not_from_the_system_version() -> anyhow::Result<()> {
    let binding = only_binding(EXTRACTOR_WORLD)?;

    // The installation is at 2.3.4; the release it uses is at 1.0.0. The
    // binding must carry the release's version, or a correctly registered
    // release can never be resolved for it.
    assert_eq!(
        binding.version.as_ref().map(ComponentVersion::as_str),
        Some("1.0.0")
    );
    Ok(())
}

#[test]
fn an_unversioned_uses_pins_no_component_version() -> anyhow::Result<()> {
    let binding = only_binding(
        r#"
system extract-10k {
 version: 2.3.4
 uses: virgil:sec-filing-extractor
 match: {
     all: [sec-filing]
 }
 reads: [sec-filing]
 writes: [financial-candidate]
 run-on: documents
}
world sec-research { version: 1.0.0
 systems: [extract-10k@2.3.4] }
"#,
    )?;

    assert_eq!(binding.component_id.as_str(), "virgil:sec-filing-extractor");
    // Unversioned `uses` deliberately pins nothing: the active release wins
    // at schedule time.
    assert_eq!(binding.version, None);
    Ok(())
}

/// Builds a descriptor for one component id/version, declaring contracts the
/// `EXTRACTOR_WORLD` binding permits.
fn descriptor(component_id: &str, version: &str) -> anyhow::Result<ComponentDescriptor> {
    Ok(ComponentDescriptor {
        component_id: ComponentId::declared(component_id)?,
        version: ComponentVersion::declared(version)?,
        abi: AbiVersion::declared("valle:vact@1.0.0")?,
        wit_contract: ObjectRef::immutable(
            "primary",
            "valle-components",
            "contracts/sec-filing-extractor.wit",
            ContentDigest::blake3("a".repeat(64))?,
            2048,
            WIT_CONTRACT_MEDIA_TYPE,
        )?,
        artifact: ObjectRef::immutable(
            "primary",
            "valle-components",
            "components/sec-filing-extractor.wasm",
            ContentDigest::blake3("b".repeat(64))?,
            4096,
            "application/wasm+component",
        )?,
        accepts: BTreeSet::from([ContractId::declared("sec-filing")?]),
        emits: BTreeSet::from([ContractId::declared("financial-candidate")?]),
        required_capabilities: BTreeSet::new(),
        default_limits: None,
        catalog: valle_core::components::ComponentCatalog::minimal(
            "catalog/sec-filing-extractor",
            "SEC filing extractor",
            "Extracts structured records from SEC filings.",
            valle_core::components::ComponentCatalogKind::Extractor,
            valle_core::components::ComponentExecutionMode::Job,
            "extractor",
            "documents",
            &BTreeSet::from([ContractId::declared("sec-filing")?]),
            &BTreeSet::from([ContractId::declared("financial-candidate")?]),
        ),
    })
}

#[test]
fn the_release_named_by_uses_is_the_one_the_binding_authorizes() -> anyhow::Result<()> {
    let binding = only_binding(EXTRACTOR_WORLD)?;

    // The registered release named by `uses` is authorized...
    binding.authorize_descriptor(&descriptor("virgil:sec-filing-extractor", "1.0.0")?)?;

    // ...while a descriptor carrying the *installation's* identity — what the
    // planner used to emit — is rejected, which is exactly the failure this
    // planner bug produced downstream.
    let error = binding
        .authorize_descriptor(&descriptor("extract-10k", "1.0.0")?)
        .expect_err("the installation id is not a component release id");
    assert!(error.to_string().contains("does not match"));

    // A right-name/wrong-version release is rejected too, because `uses`
    // pinned the version.
    let error = binding
        .authorize_descriptor(&descriptor("virgil:sec-filing-extractor", "9.9.9")?)
        .expect_err("a pinned version must be enforced");
    assert!(error.to_string().contains("does not match"));

    Ok(())
}

#[test]
fn grouped_systems_keep_their_own_component_releases() -> anyhow::Result<()> {
    // Two installations sharing one `run-on` pool collapse into a single
    // runner, but each keeps its own release identity.
    let manifest = valang::compile(
        r#"
system normalize {
 version: 1.0.0
 uses: valle:normalizer@2.0.0
 match: { all: [raw] }
 reads: [raw]
 writes: [normalized]
 run-on: documents
}
system nominate {
 version: 1.0.0
 uses: valle:nominator@3.1.0
 match: { all: [normalized] }
 reads: [normalized]
 writes: [candidate]
 run-on: documents
}
world demo { version: 1.0.0
 systems: [normalize@1.0.0, nominate@1.0.0] }
"#,
        CompileOptions::system(LanguageProfile::Valle),
    )?;
    let deployments = planner::compile("digest", &manifest, &config())?;
    let bindings = &deployments[0].runners[0].plan.bindings;

    assert_eq!(bindings.len(), 2);
    assert_eq!(bindings[0].id, "normalize");
    assert_eq!(bindings[0].component_id.as_str(), "valle:normalizer");
    assert_eq!(
        bindings[0].version.as_ref().map(ComponentVersion::as_str),
        Some("2.0.0")
    );
    assert_eq!(bindings[1].id, "nominate");
    assert_eq!(bindings[1].component_id.as_str(), "valle:nominator");
    assert_eq!(
        bindings[1].version.as_ref().map(ComponentVersion::as_str),
        Some("3.1.0")
    );
    Ok(())
}

#[test]
fn local_csv_demo_compiles_to_the_worker_release_and_routes() -> anyhow::Result<()> {
    let manifest = valang::compile(
        include_str!("../examples/local-csv.val"),
        CompileOptions::system(LanguageProfile::Valle),
    )?;
    let deployments = planner::compile("demo-manifest", &manifest, &config())?;

    assert_eq!(deployments.len(), 1);
    let deployment = &deployments[0];
    assert_eq!(deployment.world_id, "valled-demo");
    assert_eq!(deployment.runners.len(), 1);
    let runner = &deployment.runners[0].plan;
    assert_eq!(runner.tram_id, "csv");
    assert_eq!(runner.bindings[0].id, "csv-to-json");
    assert_eq!(
        runner.bindings[0].component_id.as_str(),
        "virgil.csv-to-json"
    );
    assert_eq!(
        runner.bindings[0]
            .version
            .as_ref()
            .map(ComponentVersion::as_str),
        Some("0.1.0")
    );
    assert_eq!(
        runner.transport.input,
        InputTransport::Nats {
            subject: format!(
                "valle.deployments.{}.runners.csv.runs",
                deployment.deployment_id.simple()
            ),
            consumer: format!("vworker-{}-csv", deployment.deployment_id.simple()),
        }
    );
    Ok(())
}

#[test]
fn each_deployment_owns_a_distinct_durable_consumer() -> anyhow::Result<()> {
    let manifest = valang::compile(
        include_str!("../examples/local-csv.val"),
        CompileOptions::system(LanguageProfile::Valle),
    )?;
    let first = planner::compile("demo-manifest", &manifest, &config())?;
    let second = planner::compile("demo-manifest", &manifest, &config())?;

    let first_deployment = &first[0];
    let second_deployment = &second[0];
    let InputTransport::Nats {
        consumer: first_consumer,
        ..
    } = &first_deployment.runners[0].plan.transport.input
    else {
        panic!("expected NATS input");
    };
    let InputTransport::Nats {
        consumer: second_consumer,
        ..
    } = &second_deployment.runners[0].plan.transport.input
    else {
        panic!("expected NATS input");
    };

    assert_ne!(
        first_deployment.deployment_id,
        second_deployment.deployment_id
    );
    assert_ne!(first_consumer, second_consumer);
    assert!(
        first_consumer.contains(&first_deployment.deployment_id.simple().to_string()),
        "consumer should carry its deployment identity"
    );
    assert!(
        second_consumer.contains(&second_deployment.deployment_id.simple().to_string()),
        "consumer should carry its deployment identity"
    );
    Ok(())
}

#[test]
fn planner_sets_the_deployment_baseline_from_runtime_policy() -> anyhow::Result<()> {
    let source = r#"
system extract {
 version: 1.0.0
 uses: valle:extract@1.0.0
 match: { all: [raw] }
 reads: [raw]
 writes: [candidate]
 run-on: documents
 runtime: {
     concurrency: 3
     replicas: {
         baseline: 4
         elasticity: { down: 1, up: 2 }
     }
 }
}
world demo {
 version: 1.0.0
 systems: [extract@1.0.0]
}
"#;
    let manifest = valang::compile(source, CompileOptions::system(LanguageProfile::Valle))?;
    let deployments = planner::compile("digest", &manifest, &config())?;
    let runner = &deployments[0].runners[0];
    assert_eq!(runner.replicas.baseline, 4);
    assert_eq!(runner.replicas.minimum()?, 3);
    assert_eq!(runner.replicas.maximum()?, 6);
    assert_eq!(runner.plan.worker.maximum_concurrency, 3);
    Ok(())
}

#[test]
fn pooled_systems_with_conflicting_runtime_policy_are_rejected() {
    let source = r#"
system first {
 version: 1.0.0
 uses: valle:first@1.0.0
 match: { all: [raw] }
 reads: [raw]
 writes: [normalized]
 run-on: documents
 runtime: {
     replicas: { baseline: 2 }
 }
}
system second {
 version: 1.0.0
 uses: valle:second@1.0.0
 match: { all: [normalized] }
 reads: [normalized]
 writes: [candidate]
 run-on: documents
 runtime: {
     replicas: { baseline: 4 }
 }
}
world demo {
 version: 1.0.0
 systems: [first@1.0.0, second@1.0.0]
}
"#;
    let manifest = valang::compile(source, CompileOptions::system(LanguageProfile::Valle)).unwrap();
    let error = planner::compile("digest", &manifest, &config())
        .expect_err("systems pooled onto one runner must agree on runtime policy");
    assert!(error.to_string().contains("incompatible runtime policy"));
}

#[test]
fn pooled_systems_with_conflicting_concurrency_are_rejected() {
    let source = r#"
system first {
 version: 1.0.0
 uses: valle:first@1.0.0
 match: { all: [raw] }
 reads: [raw]
 writes: [normalized]
 run-on: documents
 runtime: { concurrency: 2 }
}
system second {
 version: 1.0.0
 uses: valle:second@1.0.0
 match: { all: [normalized] }
 reads: [normalized]
 writes: [candidate]
 run-on: documents
 runtime: { concurrency: 8 }
}
world demo {
 version: 1.0.0
 systems: [first@1.0.0, second@1.0.0]
}
"#;
    let manifest = valang::compile(source, CompileOptions::system(LanguageProfile::Valle)).unwrap();
    let error = planner::compile("digest", &manifest, &config())
        .expect_err("systems pooled onto one runner must agree on worker concurrency");
    assert!(error.to_string().contains("incompatible runtime policy"));
}

// ---------------------------------------------------------------------
// event routes
// ---------------------------------------------------------------------

/// `target` writes `document`; `extractor` reads it and writes back
/// `discovered-target`. `{pools}` places the two systems on one shared pool
/// or on separate ones, and `{routes}` supplies the world's route list.
fn routed_source(target_pool: &str, extractor_pool: &str, routes: &str) -> String {
    format!(
        r#"
system target {{
 version: 1.0.0
 uses: valle:target@1.0.0
 match: {{ all: [discovered-target] }}
 reads: [discovered-target]
 writes: [document]
 run-on: {target_pool}
}}
system extractor {{
 version: 1.0.0
 uses: valle:extractor@1.0.0
 match: {{ all: [document] }}
 reads: [document]
 writes: [discovered-target]
 run-on: {extractor_pool}
}}
world demo {{
 version: 1.0.0
 systems: [target@1.0.0, extractor@1.0.0]
{routes}
}}
"#
    )
}

const BOTH_ROUTES: &str = " routes: [
   {id: target-to-extractor, from: target, to: extractor, contract: document, delivery: direct},
   {id: extractor-to-target, from: extractor, to: target, contract: discovered-target, delivery: dedupe}
 ]";

fn plan_for<'a>(
    deployment: &'a valled::proto::deploy::DeploymentPlan,
    binding_id: &str,
) -> &'a valle_core::plans::TramPlan {
    &deployment
        .runners
        .iter()
        .find(|runner| {
            runner
                .plan
                .bindings
                .iter()
                .any(|binding| binding.id == binding_id)
        })
        .expect("a runner hosts the binding")
        .plan
}

/// Hashes a runner plan with the per-compile deployment id normalized away,
/// so the digest reflects plan content rather than which UUID this run drew.
fn normalized_digest(
    deployment: &valled::proto::deploy::DeploymentPlan,
    binding_id: &str,
) -> String {
    let encoded = serde_json::to_string(plan_for(deployment, binding_id)).unwrap();
    let normalized = encoded.replace(&deployment.deployment_id.simple().to_string(), "DEPLOYMENT");
    blake3::hash(normalized.as_bytes()).to_hex().to_string()
}

#[test]
fn routes_attach_to_the_source_runner_across_separate_runners() -> anyhow::Result<()> {
    let source = routed_source("network", "documents", BOTH_ROUTES);
    let manifest = valang::compile(&source, CompileOptions::system(LanguageProfile::Valle))?;
    let deployments = planner::compile("digest", &manifest, &config())?;
    let deployment = &deployments[0];
    assert_eq!(deployment.runners.len(), 2);

    let outbound = &plan_for(deployment, "target").routes;
    assert_eq!(outbound.len(), 1);
    assert_eq!(outbound[0].route_id, "target-to-extractor");
    assert_eq!(outbound[0].source_binding_id, "target");
    assert_eq!(outbound[0].contract.as_str(), "document");
    assert_eq!(outbound[0].target_binding_id, "extractor");
    assert_eq!(outbound[0].target_tram_id, "documents");
    assert_eq!(outbound[0].delivery, RouteDelivery::Direct);
    assert_eq!(
        outbound[0].target_subject,
        format!(
            "valle.deployments.{}.runners.documents.runs",
            deployment.deployment_id.simple()
        )
    );
    // The derived subject is exactly the target runner's own input subject.
    assert!(matches!(
        &plan_for(deployment, "extractor").transport.input,
        InputTransport::Nats { subject, .. } if subject == &outbound[0].target_subject
    ));

    let back = &plan_for(deployment, "extractor").routes;
    assert_eq!(back.len(), 1);
    assert_eq!(back[0].route_id, "extractor-to-target");
    assert_eq!(back[0].contract.as_str(), "discovered-target");
    assert_eq!(back[0].target_tram_id, "network");
    assert_eq!(back[0].delivery, RouteDelivery::Dedupe);
    Ok(())
}

#[test]
fn routes_resolve_when_source_and_target_share_one_pooled_runner() -> anyhow::Result<()> {
    let source = routed_source("documents", "documents", BOTH_ROUTES);
    let manifest = valang::compile(&source, CompileOptions::system(LanguageProfile::Valle))?;
    let deployments = planner::compile("digest", &manifest, &config())?;
    let deployment = &deployments[0];
    assert_eq!(deployment.runners.len(), 1);

    let plan = &deployment.runners[0].plan;
    // Both routes land on the one runner, ordered by route id.
    assert_eq!(
        plan.routes
            .iter()
            .map(|route| route.route_id.as_str())
            .collect::<Vec<_>>(),
        vec!["extractor-to-target", "target-to-extractor"]
    );
    let shared_subject = format!(
        "valle.deployments.{}.runners.documents.runs",
        deployment.deployment_id.simple()
    );
    for route in &plan.routes {
        assert_eq!(route.target_tram_id, "documents");
        assert_eq!(route.target_subject, shared_subject);
    }
    assert_eq!(plan.routes[1].target_binding_id, "extractor");
    assert_eq!(plan.routes[0].target_binding_id, "target");
    Ok(())
}

#[test]
fn a_pinned_route_survives_serialization() -> anyhow::Result<()> {
    let source = routed_source("network", "documents", BOTH_ROUTES);
    let manifest = valang::compile(&source, CompileOptions::system(LanguageProfile::Valle))?;
    let deployments = planner::compile("digest", &manifest, &config())?;
    let plan = plan_for(&deployments[0], "target");

    let round_tripped: valle_core::plans::TramPlan =
        serde_json::from_slice(&serde_json::to_vec(plan)?)?;
    assert_eq!(&round_tripped, plan);
    round_tripped.validate()?;
    Ok(())
}

#[test]
fn reads_and_writes_alone_do_not_create_routes() -> anyhow::Result<()> {
    let source = routed_source("network", "documents", "");
    let manifest = valang::compile(&source, CompileOptions::system(LanguageProfile::Valle))?;
    let deployments = planner::compile("digest", &manifest, &config())?;
    assert!(
        deployments[0]
            .runners
            .iter()
            .all(|runner| runner.plan.routes.is_empty())
    );
    Ok(())
}

#[test]
fn changing_a_route_changes_the_source_runner_plan_digest() -> anyhow::Result<()> {
    let compile_routed = |routes: &str| -> anyhow::Result<_> {
        let source = routed_source("network", "documents", routes);
        let manifest = valang::compile(&source, CompileOptions::system(LanguageProfile::Valle))?;
        Ok(planner::compile("digest", &manifest, &config())?.remove(0))
    };

    let baseline = compile_routed(BOTH_ROUTES)?;
    let repeated = compile_routed(BOTH_ROUTES)?;
    // Rename one route. Only `extractor -> target` changes; the delivery mode
    // is left alone so this stays an admissible (dedupe-guarded) cycle.
    let altered =
        compile_routed(&BOTH_ROUTES.replace("id: extractor-to-target", "id: extractor-back"))?;

    assert_eq!(
        normalized_digest(&baseline, "target"),
        normalized_digest(&repeated, "target"),
    );
    // Only the `extractor -> target` route changed, so only that source
    // runner's plan is re-digested.
    assert_ne!(
        normalized_digest(&baseline, "extractor"),
        normalized_digest(&altered, "extractor"),
    );
    assert_eq!(
        normalized_digest(&baseline, "target"),
        normalized_digest(&altered, "target"),
    );
    Ok(())
}

#[test]
fn invalid_routes_are_rejected() -> anyhow::Result<()> {
    let cases = [
        // unknown endpoint
        (
            " routes: [{id: r, from: target, to: nowhere, contract: document}]",
            "does not bind",
        ),
        // the source does not write the contract
        (
            " routes: [{id: r, from: extractor, to: target, contract: document}]",
            "does not write",
        ),
        // the target does not read the contract
        (
            " routes: [{id: r, from: extractor, to: extractor, contract: discovered-target, delivery: dedupe}]",
            "does not read",
        ),
        // a version the contract-only runtime cannot distinguish
        (
            " routes: [{id: r, from: target, to: extractor, contract: document@1.0.0}]",
            "drop the version",
        ),
        // duplicate route ids
        (
            " routes: [
   {id: r, from: target, to: extractor, contract: document},
   {id: r, from: extractor, to: target, contract: discovered-target, delivery: dedupe}
 ]",
            "duplicate route id",
        ),
        // the same edge twice under two ids
        (
            " routes: [
   {id: first, from: target, to: extractor, contract: document},
   {id: second, from: target, to: extractor, contract: document}
 ]",
            "cannot distinguish",
        ),
        // a cycle with no dedupe route in it
        (
            " routes: [
   {id: target-to-extractor, from: target, to: extractor, contract: document},
   {id: extractor-to-target, from: extractor, to: target, contract: discovered-target}
 ]",
            "routing cycle",
        ),
    ];

    for (routes, expected) in cases {
        let source = routed_source("network", "documents", routes);
        let manifest = valang::compile(&source, CompileOptions::system(LanguageProfile::Valle))?;
        let error = planner::compile("digest", &manifest, &config())
            .expect_err(&format!("expected `{routes}` to be rejected"));
        assert!(
            error.to_string().contains(expected),
            "expected `{expected}` in `{error}`"
        );
    }
    Ok(())
}

#[test]
fn routes_reject_versioned_endpoint_contracts() -> anyhow::Result<()> {
    let route = " routes: [{id: r, from: target, to: extractor, contract: document}]";
    let baseline = routed_source("network", "documents", route);
    for source in [
        baseline.replacen("writes: [document]", "writes: [document@1.0.0]", 1),
        baseline.replacen("reads: [document]", "reads: [document@2.0.0]", 1),
        baseline.replacen(
            "writes: [document]",
            "writes: [document, document@1.0.0]",
            1,
        ),
    ] {
        let manifest = valang::compile(&source, CompileOptions::system(LanguageProfile::Valle))?;
        let error = planner::compile("digest", &manifest, &config())
            .expect_err("a routed contract cannot collapse versioned endpoint references");
        assert!(error.to_string().contains("versioned"), "{error}");
    }
    Ok(())
}

#[test]
fn a_route_cannot_cross_a_world_boundary() -> anyhow::Result<()> {
    let source = r#"
system target {
 version: 1.0.0
 uses: valle:target@1.0.0
 match: { all: [document] }
 reads: [document]
 writes: [document]
 run-on: network
}
system extractor {
 version: 1.0.0
 uses: valle:extractor@1.0.0
 match: { all: [document] }
 reads: [document]
 writes: [document]
 run-on: documents
}
world alpha {
 version: 1.0.0
 systems: [target@1.0.0]
 routes: [{id: r, from: target, to: extractor, contract: document}]
}
world beta {
 version: 1.0.0
 systems: [extractor@1.0.0]
}
"#;
    let manifest = valang::compile(source, CompileOptions::system(LanguageProfile::Valle))?;
    let error = planner::compile("digest", &manifest, &config()).unwrap_err();
    assert!(error.to_string().contains("does not bind"), "{error}");
    Ok(())
}
