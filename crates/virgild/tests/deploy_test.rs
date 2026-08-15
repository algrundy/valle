use virgil_core::plans::InputTransport;
use virgild::deploy::{
    component::{CompiledComponent, ComponentSubjects},
    container::ContainerSpec,
    deploy_config::DeploymentConfig,
    deployer::{Deployer, DeploymentBundle},
    manifest::ManifestIndex,
    names::resource_name,
};
use virlang::{CompileOptions, LanguageProfile};

const SOURCE: &str = r#"
component extract {
 type: worker
 implements: virgil:vact@1.0.0
 version: 1.0.0
 accepts: [document.raw]
 emits: [fact.candidate]
 minimum_replicas: 2
 maximum_replicas: 4
 concurrency: 2
}
component compile-facts {
 type: fact
 implements: virgil:vact@1.0.0
 version: 1.0.0
 accepts: [fact.candidate]
 emits: [fact.event]
 reads: [extracted-records, facts]
 writes: [facts]
}
component facts {
 type: authority
 implements: virgil:fact-authority@1.0.0
 version: 1.0.0
 accepts: [fact.event]
 emits: [fact.committed]
 writes: [ledger.facts]
}
component search {
 type: projection
 implements: virgil:tantivy-projector@1.0.0
 version: 1.0.0
 accepts: [fact.committed]
 writes: [tantivy.demo]
}
subsystem demo {
 type: processing
 version: 1.0.0
 external_inputs: [document.raw]
 external_outputs: [fact.committed]
 components: [workers/extract@1.0.0, facts/compile-facts@1.0.0, authorities/facts@1.0.0, projections/search@1.0.0]
 scope: tenant
}
"#;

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
fn lowers_a_bound_component_to_one_immutable_worker_plan() {
    let manifest =
        virlang::compile(SOURCE, CompileOptions::system(LanguageProfile::Virgil)).unwrap();
    let index = ManifestIndex::new(&manifest).unwrap();
    let (binding, component) = index.runnable_components().next().unwrap();
    let compiled = CompiledComponent::compile(&index, binding, component, "virgil-plans").unwrap();
    assert_eq!(compiled.plan.worker.maximum_concurrency, 2);
    assert!(
        matches!(compiled.plan.transport.input,InputTransport::Nats{ref subject,..} if subject=="virgil.systems.demo.extract.jobs")
    );
    assert_eq!(compiled.worker.desired_replicas, 2);
    assert!(
        compiled
            .worker
            .plan_key
            .starts_with("deployments/demo/components/extract/")
    );
}

#[test]
fn component_subjects_are_scoped() {
    let s = ComponentSubjects::for_component("sec-filings", "extract");
    assert_eq!(s.input, "virgil.systems.sec-filings.extract.jobs");
}
#[test]
fn container_template_runs_the_generic_worker() {
    let s = ContainerSpec::vworker("virgil/vworker:dev");
    assert_eq!(s.args, ["run"]);
}
#[test]
fn kubernetes_names_are_safe() {
    assert_eq!(resource_name("Virgil_SEC Extract"), "virgil-sec-extract");
    assert!(resource_name(&"A".repeat(100)).len() <= 63);
}

#[test]
fn deployment_bundle_uses_components_not_language_lanes() -> anyhow::Result<()> {
    let manifest = virlang::compile(SOURCE, CompileOptions::system(LanguageProfile::Virgil))?;
    let bundle = DeploymentBundle::compile(
        uuid::Uuid::nil(),
        &manifest.manifest_digest,
        &manifest,
        &config(),
    )?;
    assert_eq!(bundle.plan_count(), 2); // worker + fact
    assert_eq!(bundle.receipt.retained_roles.len(), 2); // authority + projection
    assert_eq!(bundle.receipt.workers[1].worker_kind, "fact");
    Ok(())
}

#[tokio::test]
async fn deployer_publishes_component_plans() -> anyhow::Result<()> {
    use object_store::{ObjectStoreExt, memory::InMemory, path::Path};
    use std::sync::Arc;
    let manifest = virlang::compile(SOURCE, CompileOptions::system(LanguageProfile::Virgil))?;
    let store = Arc::new(InMemory::new());
    let deployer = Deployer::with_store(config(), store.clone());
    let receipt = deployer
        .deploy(&manifest.manifest_digest, &manifest)
        .await?;
    for worker in &receipt.workers {
        let bytes = store
            .get(&Path::parse(&worker.plan_key)?)
            .await?
            .bytes()
            .await?;
        assert_eq!(
            blake3::hash(&bytes).to_hex().to_string(),
            worker.plan_digest
        );
    }
    Ok(())
}
