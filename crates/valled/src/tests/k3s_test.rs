use object_store::memory::InMemory;
use std::sync::Arc;
use valang::{CompileOptions, LanguageProfile};
use valled::{
    deploy::{
        actuate::Deployer,
        kubernetes::{KubernetesConfig, render},
    },
    proto::deploy::DeploymentConfig,
};

#[tokio::test]
async fn virlang_lowers_to_actionable_k3s_deployments() -> anyhow::Result<()> {
    let source = r#"
component extract {
    version: 1.0.0
    schema: valle:extract@1
}
component candidate {
    version: 1.0.0
    schema: valle:candidate@1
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
    with: {
        minimum_replicas: 2
        maximum_replicas: 6
        concurrency: 2
    }
}
world demo {
    version: 1.0.0
    systems: [extract-system@1.0.0]
    scope: tenant
}
"#;
    let manifest = valang::compile(source, CompileOptions::system(LanguageProfile::valle))?;
    let deployments = Deployer::with_store(
        DeploymentConfig {
            worker_image: "registry.local/vworker:dev".into(),
            plan_bucket: "valle-plans".into(),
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
            namespace: "valle-tenant-a".into(),
            minio_secret: "valle-minio".into(),
            runtime_secret: "valle-worker-runtime".into(),
            minio_endpoint: "http://minio.storage.svc:9000".into(),
            minio_region: "us-east-1".into(),
            minio_allow_http: true,
            minio_read_routes: "primary:valle-plans,primary:valle-artifacts,primary:valle-evidence"
                .into(),
            minio_output_bucket: "valle-results".into(),
            nats_url: "nats://nats.messaging.svc:4222".into(),
        },
    );

    let deployment = &resources["items"][0];
    assert_eq!(resources["kind"], "List");
    assert_eq!(deployment["apiVersion"], "apps/v1");
    assert_eq!(deployment["kind"], "Deployment");
    assert_eq!(deployment["metadata"]["namespace"], "valle-tenant-a");
    assert_eq!(deployment["metadata"]["name"], "valle-demo-extract");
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
                .starts_with("deployments/demo/runners/extract/")
    }));
    assert!(env.iter().any(|entry| {
        entry["name"] == "MINIO_SECRET_KEY"
            && entry["valueFrom"]["secretKeyRef"]["name"] == "valle-minio"
    }));
    assert!(env.iter().any(|entry| {
        entry["name"] == "NATS_URL" && entry["value"] == "nats://nats.messaging.svc:4222"
    }));
    Ok(())
}
