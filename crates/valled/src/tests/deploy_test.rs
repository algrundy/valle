use std::sync::Arc;

use object_store::{ObjectStoreExt, memory::InMemory, path::Path};
use valang::{CompileOptions, LanguageProfile};
use valled::{
    deploy::{actuate::Deployer, names::resource_name},
    proto::deploy::DeploymentConfig,
};

const SOURCE: &str = r#"
component extract {
 version: 1.0.0
 schema: valle:extract@1
}
component candidate {
 version: 1.0.0
 schema: valle:candidate@1
}
component facts {
 version: 1.0.0
 schema: valle:facts@1
}
system extract-system {
 version: 1.0.0
 uses: valle:extract@1.0.0
 match: {
     all: [extract]
 }
 reads: [extract]
 writes: [candidate]
 run-on: extract
 runtime: {
     concurrency: 2
     replicas: {
         baseline: 3
         elasticity: { down: 1, up: 1 }
     }
 }
}
system compile-facts {
 version: 1.0.0
 uses: valle:compile-facts@1.0.0
 match: {
     all: [candidate]
 }
 reads: [candidate]
 writes: [facts]
}
world demo {
 version: 1.0.0
 systems: [extract-system@1.0.0, compile-facts@1.0.0]
 scope: tenant
}
"#;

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

#[tokio::test]
async fn deployer_publishes_one_plan_per_runner() -> anyhow::Result<()> {
    let manifest = valang::compile(SOURCE, CompileOptions::system(LanguageProfile::valle))?;
    let store = Arc::new(InMemory::new());
    let deployments = Deployer::with_store(config(), store.clone())
        .deploy(&manifest.manifest_digest, &manifest)
        .await?;
    let deployment = &deployments[0];
    assert_eq!(deployments.len(), 1);
    assert_eq!(deployment.runners.len(), 2);
    let extract = deployment
        .runners
        .iter()
        .find(|tram| tram.plan.tram_id == "extract")
        .unwrap();
    assert_eq!(extract.replicas.baseline, 3);
    assert_eq!(extract.replicas.minimum()?, 2);
    assert_eq!(extract.replicas.maximum()?, 4);
    assert_eq!(extract.plan.worker.maximum_concurrency, 2);
    for runner in &deployment.runners {
        let bytes = store
            .get(&Path::parse(runner.object.object_key())?)
            .await?
            .bytes()
            .await?;
        assert_eq!(
            blake3::hash(&bytes).to_hex().as_str(),
            runner.object.digest().hex()
        );
    }
    Ok(())
}

#[tokio::test]
async fn deployer_publishes_every_system() -> anyhow::Result<()> {
    let source = r#"
component shared {
 version: 1.0.0
 schema: valle:shared@1
}
system run-shared {
 version: 1.0.0
 uses: valle:run-shared@1.0.0
 match: {
     all: [shared]
 }
 reads: [shared]
 writes: [shared]
}
world alpha {
 version: 1.0.0
 systems: [run-shared@1.0.0]
}
world beta {
 version: 1.0.0
 systems: [run-shared@1.0.0]
}
"#;
    let manifest = valang::compile(source, CompileOptions::system(LanguageProfile::valle))?;
    let store = Arc::new(InMemory::new());
    let deployments = Deployer::with_store(config(), store.clone())
        .deploy(&manifest.manifest_digest, &manifest)
        .await?;

    assert_eq!(deployments.len(), 2);
    for deployment in &deployments {
        assert_eq!(deployment.runners.len(), 1);
        let runner = &deployment.runners[0];
        assert_eq!(runner.plan.system_id, deployment.world_id);
        store.get(&Path::parse(runner.object.object_key())?).await?;
    }
    Ok(())
}

#[test]
fn kubernetes_names_are_safe() {
    assert_eq!(resource_name("valle_SEC Extract"), "valle-sec-extract");
    assert!(resource_name(&"A".repeat(100)).len() <= 63);
}
