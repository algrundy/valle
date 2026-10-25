use std::sync::Arc;

use futures_util::TryStreamExt;
use object_store::{ObjectStore, memory::InMemory};
use valang::{CompileOptions, LanguageProfile};
use valled::{deploy::actuate::Deployer, proto::deploy::DeploymentConfig};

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
async fn routed_worlds_are_refused_before_any_plan_is_published() -> anyhow::Result<()> {
    let source = r#"
system target {
 version: 1.0.0
 uses: valle:target@1.0.0
 match: { all: [discovered-target] }
 reads: [discovered-target]
 writes: [document]
}
system extractor {
 version: 1.0.0
 uses: valle:extractor@1.0.0
 match: { all: [document] }
 reads: [document]
 writes: [discovered-target]
}
world demo {
 version: 1.0.0
 systems: [target@1.0.0, extractor@1.0.0]
 routes: [
  {id: forward, from: target, to: extractor, contract: document, delivery: direct},
  {id: return, from: extractor, to: target, contract: discovered-target, delivery: dedupe}
 ]
}
"#;
    let manifest = valang::compile(source, CompileOptions::system(LanguageProfile::Valle))?;
    let store = Arc::new(InMemory::new());
    let error = Deployer::with_store(config(), store.clone())
        .deploy(&manifest.manifest_digest, &manifest)
        .await
        .expect_err("routed worlds cannot activate before dispatch exists");
    assert!(
        error
            .to_string()
            .contains("dedupe routes are blocked until Vdupe admission is implemented"),
        "{error}"
    );
    let objects: Vec<_> = store.list(None).try_collect().await?;
    assert!(
        objects.is_empty(),
        "a rejected route published plan objects"
    );
    Ok(())
}

#[tokio::test]
async fn direct_acyclic_routes_are_accepted_and_published() -> anyhow::Result<()> {
    let source = r#"
system target {
 version: 1.0.0
 uses: valle:target@1.0.0
 match: { all: [discovered-target] }
 reads: [discovered-target]
 writes: [document]
}
system extractor {
 version: 1.0.0
 uses: valle:extractor@1.0.0
 match: { all: [document] }
 reads: [document]
 writes: [records]
}
world demo {
 version: 1.0.0
 systems: [target@1.0.0, extractor@1.0.0]
 routes: [
  {id: forward, from: target, to: extractor, contract: document, delivery: direct}
 ]
}
"#;
    let manifest = valang::compile(source, CompileOptions::system(LanguageProfile::Valle))?;
    let store = Arc::new(InMemory::new());
    let deployments = Deployer::with_store(config(), store.clone())
        .deploy(&manifest.manifest_digest, &manifest)
        .await?;
    assert_eq!(deployments.len(), 1);
    assert_eq!(deployments[0].world_id, "demo");

    let objects: Vec<_> = store.list(None).try_collect().await?;
    assert!(
        !objects.is_empty(),
        "direct route deployment must publish plan objects"
    );
    Ok(())
}
