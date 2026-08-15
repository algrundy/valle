use object_store::memory::InMemory;
use std::sync::Arc;
use virgild::deploy::{
    deploy_config::DeploymentConfig,
    deployer::Deployer,
    kubernetes::{KubernetesConfig, render},
};
use virlang::{CompileOptions, LanguageProfile};

#[tokio::test]
async fn virlang_lowers_to_actionable_k3s_deployments() -> anyhow::Result<()> {
    let source = r#"
component extract {
    type: worker
    implements: virgil:vact@1.0.0
    version: 1.0.0
    abi: virgil:vact@1.0.0
    accepts: [document.raw]
    emits: [fact.candidate]
    minimum_replicas: 2
    maximum_replicas: 6
    concurrency: 2
}
subsystem demo {
    version: 1.0.0
    document_types: [budget]
    external_inputs: [document.raw]
    external_outputs: [fact.candidate]
    components: [workers/extract@1.0.0]
    scope: tenant
}
"#;
    let manifest = virlang::compile(source, CompileOptions::system(LanguageProfile::Virgil))?;
    let deployments = Deployer::with_store(
        DeploymentConfig {
            worker_image: "registry.local/vworker:dev".into(),
            plan_bucket: "virgil-plans".into(),
            minio_endpoint: "http://unused".into(),
            minio_region: "us-east-1".into(),
            minio_access_key: "development".into(),
            minio_secret_key: "development".into(),
            minio_allow_http: true,
        },
        Arc::new(InMemory::new()),
    )
    .deploy(&manifest.manifest_digest, &manifest)
    .await?;

    let resources = render(
        &deployments[0],
        &KubernetesConfig {
            namespace: "virgil-tenant-a".into(),
            minio_secret: "virgil-minio".into(),
            runtime_secret: "virgil-worker-runtime".into(),
            minio_endpoint: "http://minio.storage.svc:9000".into(),
            minio_region: "us-east-1".into(),
            minio_allow_http: true,
            minio_read_routes:
                "primary:virgil-plans,primary:virgil-artifacts,primary:virgil-evidence".into(),
            minio_output_bucket: "virgil-results".into(),
            nats_url: "nats://nats.messaging.svc:4222".into(),
        },
    );

    let deployment = &resources["items"][0];
    assert_eq!(resources["kind"], "List");
    assert_eq!(deployment["apiVersion"], "apps/v1");
    assert_eq!(deployment["kind"], "Deployment");
    assert_eq!(deployment["metadata"]["namespace"], "virgil-tenant-a");
    assert_eq!(deployment["metadata"]["name"], "virgil-demo-extract");
    assert_eq!(deployment["spec"]["replicas"], 2);
    assert_eq!(
        deployment["spec"]["template"]["spec"]["containers"][0]["image"],
        "registry.local/vworker:dev"
    );
    let env = deployment["spec"]["template"]["spec"]["containers"][0]["env"]
        .as_array()
        .unwrap();
    assert!(env.iter().any(|entry| {
        entry["name"] == "VWORKER_PLAN_KEY"
            && entry["value"]
                .as_str()
                .unwrap()
                .starts_with("deployments/demo/trams/extract/")
    }));
    assert!(env.iter().any(|entry| {
        entry["name"] == "MINIO_SECRET_KEY"
            && entry["valueFrom"]["secretKeyRef"]["name"] == "virgil-minio"
    }));
    assert!(env.iter().any(|entry| {
        entry["name"] == "NATS_URL" && entry["value"] == "nats://nats.messaging.svc:4222"
    }));
    Ok(())
}
