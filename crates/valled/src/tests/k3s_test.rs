use crate::{
    deploy::{
        actuate::Deployer,
        kubernetes::{KubernetesConfig, render},
    },
    proto::{
        deploy::DeploymentConfig,
        security::{EnvelopeAlgorithm, EnvelopeContext, SealedResourceEnvelope},
    },
};
use object_store::memory::InMemory;
use std::sync::Arc;
use uuid::Uuid;
use valang::{CompileOptions, LanguageProfile};

#[tokio::test]
async fn virlang_lowers_to_actionable_k3s_deployments() -> anyhow::Result<()> {
    let source = r#"
component extract {
    version: 1.0.0
    schema: "valle:extract@1"
}
component candidate {
    version: 1.0.0
    schema: "valle:candidate@1"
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
            baseline: 2
            elasticity: { down: 0, up: 4 }
        }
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
    )?;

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

#[test]
fn sealed_service_uses_a_mounted_identity_instead_of_database_environment() -> anyhow::Result<()> {
    let manifest = valang::compile(
        r#"
system fact-store {
    version: 1.0.0
    uses: valle:fact-store@1.0.0
    lane: service
    reads: [facts]
}
world demo {
    version: 1.0.0
    systems: [fact-store@1.0.0]
}
"#,
        CompileOptions::system(LanguageProfile::Valle),
    )?;
    let config = DeploymentConfig {
        worker_image: "registry.local/vworker:dev".into(),
        plan_bucket: "valle-plans".into(),
        minio_endpoint: "http://unused".into(),
        minio_region: "us-east-1".into(),
        minio_access_key: "development".into(),
        minio_secret_key: "development".into(),
        minio_allow_http: true,
    };
    let mut deployments = crate::deploy::planner::compile("manifest", &manifest, &config)?;
    let deployment = &mut deployments[0];
    let runner = &mut deployment.runners[0];
    runner
        .service
        .as_mut()
        .unwrap()
        .sealed_resources
        .push(SealedResourceEnvelope::new(
            EnvelopeAlgorithm::AgeX25519,
            EnvelopeContext {
                envelope_id: Uuid::now_v7(),
                deployment_id: deployment.deployment_id,
                world_id: deployment.world_id.clone(),
                runner_id: runner.plan.tram_id.clone(),
                service_id: runner.plan.tram_id.clone(),
                resource_alias: "database".into(),
                resource_id: "facts-primary".into(),
                credential_version: 1,
                recipient_key_id: "service-key-v1".into(),
                created_unix_ms: 1,
                expires_unix_ms: None,
            },
            b"encrypted",
        )?);

    let resources = render(
        deployment,
        &KubernetesConfig {
            namespace: "valle-tenant-a".into(),
            minio_secret: "valle-minio".into(),
            runtime_secret: "valle-worker-runtime".into(),
            minio_endpoint: "http://minio.storage.svc:9000".into(),
            minio_region: "us-east-1".into(),
            minio_allow_http: true,
            minio_read_routes: "primary:valle-plans,primary:valle-components".into(),
            minio_output_bucket: "valle-results".into(),
            nats_url: "nats://nats.messaging.svc:4222".into(),
        },
    )?;
    let pod = &resources["items"][0]["spec"]["template"]["spec"];
    let environment = pod["containers"][0]["env"].as_array().unwrap();
    assert!(
        environment.iter().any(|entry| {
            entry["name"] == "VWORKER_SERVICE_ID" && entry["value"] == "fact-store"
        })
    );
    assert!(
        environment
            .iter()
            .any(|entry| entry["name"] == "VWORKER_SEALED_RESOURCES_JSON")
    );
    assert!(!environment.iter().any(|entry| {
        entry["name"] == "VWORKER_CLICKHOUSE_URL" || entry["name"] == "VWORKER_POSTGRES_URL"
    }));
    assert!(pod["volumes"].as_array().unwrap().iter().any(|volume| {
        volume["name"] == "service-identity"
            && volume["secret"]["items"][0]["key"] == "service-identity"
    }));
    Ok(())
}
