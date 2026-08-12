use uuid::Uuid;
use virgild::deploy::{
    aux::{components, lane_plan, subsystem},
    container::{ContainerSpec, RetainedRole},
    deploy_config::{DeployedWorker, DeploymentIntent, DeploymentReceipt},
    kubernetes::{KubernetesConfig, render_intent},
};
use virlang::{CompileOptions, DeclarationKind as Kind, LanguageProfile};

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
    let subsystem = subsystem(&manifest)?;
    let lane = manifest
        .declarations_of(Kind::Lane)
        .next()
        .ok_or_else(|| anyhow::anyhow!("missing lane"))?;

    // This is the pure portion of Deployer::deploy: prove the worker plan that
    // will be stored in MinIO is valid before producing cluster desired state.
    let plan = lane_plan(
        &subsystem.id,
        subsystem.text("scope").unwrap(),
        lane,
        &components(&manifest),
        "virgil.systems.demo.extract.jobs",
        "virgil.systems.demo.extract.results",
    )?;
    plan.validate()?;

    let deployment_id = Uuid::nil();
    let worker = DeployedWorker {
        worker_id: lane.id.clone(),
        worker_kind: "lane".into(),
        minimum_replicas: 2,
        maximum_replicas: 6,
        desired_replicas: 2,
        input_subject: "virgil.systems.demo.extract.jobs".into(),
        output_subject: "virgil.systems.demo.extract.results".into(),
        plan_bucket: "virgil-plans".into(),
        plan_key: "deployments/demo/extract/abc123.json".into(),
        plan_digest: "a".repeat(64),
        instances: vec![],
    };
    let receipt = DeploymentReceipt {
        deployment_id,
        intent: DeploymentIntent {
            schema_version: 1,
            deployment_id,
            manifest_digest: manifest.manifest_digest.clone(),
            container: ContainerSpec::dummy(
                "demo",
                "registry.local/vworker:dev",
                vec![worker.plan_key.clone()],
            ),
            workers: vec![worker.clone()],
        },
        workers: vec![worker],
        retained_roles: Vec::<RetainedRole>::new(),
    };

    let resources = render_intent(
        &receipt.intent,
        &KubernetesConfig {
            namespace: "virgil-tenant-a".into(),
            minio_secret: "virgil-minio".into(),
            minio_endpoint: "http://minio.storage.svc:9000".into(),
            minio_region: "us-east-1".into(),
            minio_allow_http: true,
        },
    );

    let deployment = &resources["items"][0];
    assert_eq!(resources["kind"], "List");
    assert_eq!(deployment["apiVersion"], "apps/v1");
    assert_eq!(deployment["kind"], "Deployment");
    assert_eq!(deployment["metadata"]["namespace"], "virgil-tenant-a");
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
            && entry["value"] == "deployments/demo/extract/abc123.json"
    }));
    assert!(env.iter().any(|entry| {
        entry["name"] == "MINIO_SECRET_KEY"
            && entry["valueFrom"]["secretKeyRef"]["name"] == "virgil-minio"
    }));
    Ok(())
}
