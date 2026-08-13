use uuid::Uuid;
use virgild::deploy::{
    deploy_config::DeploymentConfig,
    deployer::DeploymentBundle,
    kubernetes::{KubernetesConfig, render_intent},
};
use virlang::{CompileOptions, LanguageProfile};

#[test]
fn virlang_lowers_to_actionable_k3s_deployments() -> anyhow::Result<()> {
    let source = r#"
component demo.extractor {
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
    components: [demo.extractor@1.0.0]
    accepts: [document.raw]
    emits: [fact.candidate]
    minimum_replicas: 2
    maximum_replicas: 6
    concurrency: 2
    ordering: unordered
    audit_subject: virgil.audit.demo.extract
    audit_failure: required
}
"#;
    let manifest = virlang::compile(source, CompileOptions::system(LanguageProfile::Virgil))?;
    let deployment_id = Uuid::nil();
    let bundle = DeploymentBundle::compile(
        deployment_id,
        &manifest.manifest_digest,
        &manifest,
        &DeploymentConfig {
            worker_image: "registry.local/vworker:dev".into(),
            plan_bucket: "virgil-plans".into(),
            minio_endpoint: "http://unused".into(),
            minio_region: "us-east-1".into(),
            minio_access_key: "development".into(),
            minio_secret_key: "development".into(),
            minio_allow_http: true,
        },
    )?;
    let receipt = bundle.receipt;

    let resources = render_intent(
        &receipt.intent,
        &KubernetesConfig {
            namespace: "virgil-tenant-a".into(),
            minio_secret: "virgil-minio".into(),
            minio_endpoint: "http://minio.storage.svc:9000".into(),
            minio_region: "us-east-1".into(),
            minio_allow_http: true,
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
                .starts_with("deployments/demo/extract/")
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
