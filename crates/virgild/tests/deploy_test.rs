use std::sync::Arc;

use object_store::{ObjectStoreExt, memory::InMemory, path::Path};
use virgild::deploy::{deploy_config::DeploymentConfig, deployer::Deployer, names::resource_name};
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

#[tokio::test]
async fn deployer_publishes_one_plan_per_tram() -> anyhow::Result<()> {
    let manifest = virlang::compile(SOURCE, CompileOptions::system(LanguageProfile::Virgil))?;
    let store = Arc::new(InMemory::new());
    let deployments = Deployer::with_store(config(), store.clone())
        .deploy(&manifest.manifest_digest, &manifest)
        .await?;
    let deployment = &deployments[0];
    assert_eq!(deployments.len(), 1);
    assert_eq!(deployment.trams.len(), 2);
    let extract = deployment
        .trams
        .iter()
        .find(|tram| tram.plan.tram_id == "extract")
        .unwrap();
    assert_eq!(extract.minimum_replicas, 2);
    assert_eq!(extract.maximum_replicas, 4);
    assert_eq!(extract.plan.worker.maximum_concurrency, 2);
    for tram in &deployment.trams {
        let bytes = store
            .get(&Path::parse(tram.object.object_key())?)
            .await?
            .bytes()
            .await?;
        assert_eq!(
            blake3::hash(&bytes).to_hex().as_str(),
            tram.object.digest().hex()
        );
    }
    Ok(())
}

#[tokio::test]
async fn deployer_publishes_every_subsystem() -> anyhow::Result<()> {
    let source = r#"
component shared {
 type: worker
 implements: virgil:vact@1.0.0
 version: 1.0.0
 accepts: [document.raw]
 emits: [document.normalized]
}
subsystem alpha {
 version: 1.0.0
 components: [workers/shared@1.0.0]
}
subsystem beta {
 version: 1.0.0
 components: [workers/shared@1.0.0]
}
"#;
    let manifest = virlang::compile(source, CompileOptions::system(LanguageProfile::Virgil))?;
    let store = Arc::new(InMemory::new());
    let deployments = Deployer::with_store(config(), store.clone())
        .deploy(&manifest.manifest_digest, &manifest)
        .await?;

    assert_eq!(deployments.len(), 2);
    for deployment in &deployments {
        assert_eq!(deployment.trams.len(), 1);
        let tram = &deployment.trams[0];
        assert_eq!(tram.plan.subsystem_id, deployment.subsystem_id);
        store.get(&Path::parse(tram.object.object_key())?).await?;
    }
    Ok(())
}

#[test]
fn kubernetes_names_are_safe() {
    assert_eq!(resource_name("Virgil_SEC Extract"), "virgil-sec-extract");
    assert!(resource_name(&"A".repeat(100)).len() <= 63);
}
