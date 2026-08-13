use virgil_core::plans::InputTransport;
use virgild::deploy::{
    container::ContainerSpec,
    deploy_config::DeploymentConfig,
    deployer::{Deployer, DeploymentBundle},
    lane::{CompiledLane, LaneSubjects},
    manifest::ManifestIndex,
    names::resource_name,
};
use virlang::{CompileOptions, DeclarationKind as Kind, LanguageProfile};

fn config() -> DeploymentConfig {
    DeploymentConfig {
        worker_image: "registry.local/vworker:dev".into(),
        plan_bucket: "virgil-plans".into(),
        minio_endpoint: "http://unused".into(),
        minio_region: "us-east-1".into(),
        minio_access_key: "development".into(),
        minio_secret_key: "development".into(),
        minio_allow_http: true,
    }
}

#[test]
fn lowers_a_lane_to_one_immutable_worker_plan() {
    let source = r#"
                component demo.component {
                implements: virgil:vact@1.0.0
                version: 1.0.0
                abi: virgil:vact@1.0.0
                accepts: [document.raw]
                emits: [fact.candidate]
                }
                subsystem demo {
                version: 1.0.0
                document_types: [budget]
                external_inputs: [document.raw]
                external_outputs: [fact.candidate]
                lanes: [extract]
                scope: tenant
                }
                lane extract {
                subsystem: demo
                class: target
                engine: vact
                components: [demo.component@1.0.0]
                accepts: [document.raw]
                emits: [fact.candidate]
                minimum_replicas: 1
                maximum_replicas: 4
                concurrency: 2
                ordering: unordered
                audit_subject: virgil.audit.demo.extract
                audit_failure: required
                }
                "#;
    let manifest =
        virlang::compile(source, CompileOptions::system(LanguageProfile::Virgil)).unwrap();
    let index = ManifestIndex::new(&manifest).unwrap();
    let lane = manifest
        .declarations
        .iter()
        .find(|value| value.kind == Kind::Lane)
        .unwrap();
    let compiled = CompiledLane::compile(&index, lane, "virgil-plans").unwrap();
    assert_eq!(compiled.plan.subsystem.pipeline.stages.len(), 1);
    assert_eq!(compiled.plan.worker.maximum_concurrency, 2);
    assert!(
        matches!(compiled.plan.subsystem.transport.input, InputTransport::Nats { ref subject, .. } if subject == "virgil.systems.demo.extract.jobs")
    );
    assert_eq!(compiled.worker.desired_replicas, 1);
    assert!(
        compiled
            .worker
            .plan_key
            .starts_with("deployments/demo/extract/")
    );
    assert_eq!(compiled.worker.plan_digest.len(), 64);
}

#[test]
fn container_template_runs_the_generic_worker() {
    let spec = ContainerSpec::vworker("virgil/vworker:dev");
    assert_eq!(spec.image, "virgil/vworker:dev");
    assert_eq!(spec.args, ["run"]);
}

#[test]
fn lane_subjects_are_derived_from_scoped_lane_identity() {
    let subjects = LaneSubjects::for_lane("sec-filings", "extract");
    assert_eq!(subjects.input, "virgil.systems.sec-filings.extract.jobs");
    assert_eq!(
        subjects.output,
        "virgil.systems.sec-filings.extract.results"
    );
}

#[test]
fn kubernetes_names_are_dns_safe_and_bounded() {
    assert_eq!(resource_name("Virgil_SEC Extract"), "virgil-sec-extract");
    assert_eq!(resource_name("___"), "virgil");
    assert!(resource_name(&"A".repeat(100)).len() <= 63);
}

#[tokio::test]
async fn deployer_publishes_the_lane_plan_and_immutable_intent() -> anyhow::Result<()> {
    use std::sync::Arc;

    use object_store::{ObjectStoreExt, memory::InMemory, path::Path};
    let source = r#"
component demo.component {
 implements: virgil:vact@1.0.0
 version: 1.0.0
 abi: virgil:vact@1.0.0
 accepts: [document.raw]
 emits: [fact.candidate]
}
subsystem demo {
 version: 1.0.0
 document_types: [budget]
 external_inputs: [document.raw]
 external_outputs: [fact.candidate]
 lanes: [extract]
 scope: tenant
}
lane extract {
 subsystem: demo
 class: target
 engine: vact
 components: [demo.component@1.0.0]
 accepts: [document.raw]
 emits: [fact.candidate]
 minimum_replicas: 1
 maximum_replicas: 2
 concurrency: 1
 ordering: unordered
 audit_subject: virgil.audit.demo.extract
 audit_failure: required
}
"#;
    let manifest = virlang::compile(source, CompileOptions::system(LanguageProfile::Virgil))?;
    let store = Arc::new(InMemory::new());
    let deployer = Deployer::with_store(config(), store.clone());
    let receipt = deployer
        .deploy(&manifest.manifest_digest, &manifest)
        .await?;

    let worker = &receipt.workers[0];
    let plan = store
        .get(&Path::parse(&worker.plan_key)?)
        .await?
        .bytes()
        .await?;
    assert_eq!(blake3::hash(&plan).to_hex().to_string(), worker.plan_digest);

    let intent_bytes = serde_json::to_vec(&receipt.intent)?;
    let intent_digest = blake3::hash(&intent_bytes).to_hex().to_string();
    let intent_key = format!(
        "deployment-intents/{}/{intent_digest}.json",
        receipt.deployment_id
    );
    let stored_intent = store.get(&Path::parse(intent_key)?).await?.bytes().await?;
    assert_eq!(stored_intent.as_ref(), intent_bytes.as_slice());
    Ok(())
}

#[test]
fn deployment_bundle_is_a_pure_one_plan_per_lane_lowering() -> anyhow::Result<()> {
    let source = r#"
component demo.component {
 implements: virgil:vact@1.0.0
 version: 1.0.0
 abi: virgil:vact@1.0.0
 accepts: [document.raw, fact.candidate]
 emits: [fact.candidate, fact.stable]
}
subsystem demo {
 version: 1.0.0
 document_types: [budget]
 external_inputs: [document.raw]
 external_outputs: [fact.stable]
 lanes: [extract, analyze]
 scope: tenant
}
lane extract {
 subsystem: demo
 class: target
 engine: vact
 components: [demo.component@1.0.0]
 accepts: [document.raw]
 emits: [fact.candidate]
 minimum_replicas: 1
 maximum_replicas: 2
 concurrency: 1
 ordering: unordered
 audit_subject: virgil.audit.demo.extract
 audit_failure: required
}
lane analyze {
 subsystem: demo
 class: enrichment
 engine: vact
 components: [demo.component@1.0.0]
 accepts: [fact.candidate]
 emits: [fact.stable]
 minimum_replicas: 2
 maximum_replicas: 4
 concurrency: 2
 ordering: unordered
 audit_subject: virgil.audit.demo.analyze
 audit_failure: best_effort
}
"#;
    let manifest = virlang::compile(source, CompileOptions::system(LanguageProfile::Virgil))?;
    let bundle = DeploymentBundle::compile(
        uuid::Uuid::nil(),
        &manifest.manifest_digest,
        &manifest,
        &config(),
    )?;
    assert_eq!(bundle.plan_count(), bundle.receipt.workers.len());
    assert_eq!(bundle.plan_count(), 2);
    assert_eq!(bundle.receipt.intent.subsystem_id, "demo");
    assert_eq!(bundle.receipt.intent.workers, bundle.receipt.workers);
    Ok(())
}
