use crate::{
    deploy::{
        actuate::Deployer,
        kubernetes::{KubernetesConfig, render},
        names::runner_workload_name,
    },
    proto::{
        deploy::DeploymentConfig,
        security::{EnvelopeAlgorithm, EnvelopeContext, SealedResourceEnvelope},
    },
};
use object_store::memory::InMemory;
use serde_json::json;
use std::{collections::BTreeSet, sync::Arc};
use uuid::Uuid;
use valang::{CompileOptions, LanguageProfile};
use valle_core::{
    components::{
        ComponentCatalog, ComponentCatalogKind, ComponentExecutionMode, ComponentId,
        ComponentVersion, ContractId,
    },
    objects::{ContentDigest, ObjectRef},
    services::{
        NativeServiceDescriptor, OciImageReference, SERVICE_CONFIGURATION_SCHEMA_MEDIA_TYPE,
        ServiceHttpEndpoint, ServiceResourceKind, ServiceStartup,
    },
};

fn fact_store_descriptor() -> anyhow::Result<NativeServiceDescriptor> {
    let accepts = BTreeSet::from([ContractId::declared("facts")?]);
    let emits = BTreeSet::new();
    Ok(NativeServiceDescriptor {
        service_id: ComponentId::declared("valle:fact-store")?,
        version: ComponentVersion::declared("1.0.0")?,
        image: OciImageReference::pinned(
            "registry.local/valle/fact-store",
            ContentDigest::sha256("b".repeat(64))?,
        )?,
        startup: ServiceStartup {
            executable: "fact-store".into(),
            arguments: vec!["serve".into()],
        },
        http: ServiceHttpEndpoint {
            port: 8080,
            liveness_path: "/health/live".into(),
            readiness_path: "/health/ready".into(),
        },
        configuration_schema: ObjectRef::immutable(
            "primary",
            "valle-services",
            "schemas/fact-store/1.0.0/config.schema.json",
            ContentDigest::blake3("c".repeat(64))?,
            128,
            SERVICE_CONFIGURATION_SCHEMA_MEDIA_TYPE,
        )?,
        required_resources: BTreeSet::from([ServiceResourceKind::Postgres]),
        accepts: accepts.clone(),
        emits: emits.clone(),
        catalog: ComponentCatalog::minimal(
            "catalog/fact-store",
            "Fact store",
            "Stores facts through a deployment-pinned backend.",
            ComponentCatalogKind::Service,
            ComponentExecutionMode::Resident,
            "writer",
            "facts",
            &accepts,
            &emits,
        ),
    })
}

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
    assert_eq!(
        deployment["metadata"]["name"],
        runner_workload_name(deployments[0].deployment_id, "extract").as_str()
    );
    assert_eq!(deployment["spec"]["replicas"], 2);
    // A system runner is one Vworker and nothing else.
    let containers = deployment["spec"]["template"]["spec"]["containers"]
        .as_array()
        .unwrap();
    assert_eq!(containers.len(), 1);
    assert_eq!(containers[0]["name"], "vworker");
    assert_eq!(
        deployment["spec"]["template"]["spec"]["terminationGracePeriodSeconds"],
        30
    );
    for labels in [
        &deployment["metadata"]["labels"],
        &deployment["spec"]["template"]["metadata"]["labels"],
    ] {
        assert_eq!(labels["app.kubernetes.io/managed-by"], "valled");
        assert_eq!(
            labels["valle.dev/deployment-id"],
            deployments[0].deployment_id.to_string()
        );
        assert_eq!(labels["valle.dev/world-id"], "demo");
        assert_eq!(labels["valle.dev/runner-id"], "extract");
    }
    assert_eq!(
        deployment["metadata"]["annotations"]["valle.dev/plan-digest"],
        deployments[0].runners[0].object.digest().hex()
    );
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
    crate::deploy::planner::attach_native_services(
        &manifest,
        &mut deployments,
        &[fact_store_descriptor()?],
    )?;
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
    let items = resources["items"].as_array().unwrap();
    let config_map = items
        .iter()
        .find(|item| item["kind"] == "ConfigMap")
        .unwrap();
    let service_configuration: serde_json::Value =
        serde_json::from_str(config_map["data"]["service.json"].as_str().unwrap())?;
    assert_eq!(
        service_configuration["runtime"]["listen_address"],
        "127.0.0.1:8080"
    );
    assert_eq!(service_configuration["service_id"], "fact-store");

    let deployment_resource = items
        .iter()
        .find(|item| item["kind"] == "Deployment")
        .unwrap();
    let pod = &deployment_resource["spec"]["template"]["spec"];
    assert_eq!(pod["containers"].as_array().unwrap().len(), 2);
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
    assert!(environment.iter().any(|entry| {
        entry["name"] == "VWORKER_NATIVE_SERVICE_URL" && entry["value"] == "http://127.0.0.1:8080"
    }));

    let native = &pod["containers"][1];
    assert_eq!(native["name"], "service");
    assert_eq!(
        native["image"],
        format!("registry.local/valle/fact-store@sha256:{}", "b".repeat(64))
    );
    assert_eq!(native["command"][0], "fact-store");
    assert_eq!(native["args"][0], "serve");
    assert!(
        !native["env"]
            .as_array()
            .unwrap()
            .iter()
            .any(|entry| entry["name"] == "NATS_URL")
    );
    for volume in ["service-config", "service-resources", "service-auth"] {
        assert!(
            pod["containers"][0]["volumeMounts"]
                .as_array()
                .unwrap()
                .iter()
                .any(|mount| mount["name"] == volume)
        );
        assert!(
            native["volumeMounts"]
                .as_array()
                .unwrap()
                .iter()
                .any(|mount| mount["name"] == volume)
        );
    }
    assert!(pod["volumes"].as_array().unwrap().iter().any(|volume| {
        volume["name"] == "service-identity"
            && volume["secret"]["items"][0]["key"] == "service-identity"
    }));
    Ok(())
}

fn kubernetes_config() -> KubernetesConfig {
    KubernetesConfig {
        namespace: "valle-tenant-a".into(),
        minio_secret: "valle-minio".into(),
        runtime_secret: "valle-worker-runtime".into(),
        minio_endpoint: "http://minio.storage.svc:9000".into(),
        minio_region: "us-east-1".into(),
        minio_allow_http: true,
        minio_read_routes: "primary:valle-plans,primary:valle-components".into(),
        minio_output_bucket: "valle-results".into(),
        nats_url: "nats://nats.messaging.svc:4222".into(),
    }
}

/// Compiles one world holding both lanes: a pooled system runner and a
/// resident service runner.
fn mixed_lane_deployment() -> anyhow::Result<crate::proto::deploy::DeploymentPlan> {
    let source = r#"
component raw {
    version: 1.0.0
    schema: "valle:raw@1"
}
component processed {
    version: 1.0.0
    schema: "valle:processed@1"
}
system worker {
    version: 1.0.0
    uses: valle:raw@1.0.0
    match: {
        all: [raw]
    }
    reads: [raw]
    writes: [processed]
    run-on: worker
}
system fact-store {
    version: 1.0.0
    uses: valle:fact-store@1.0.0
    lane: service
    reads: [facts]
}
world demo {
    version: 1.0.0
    systems: [worker@1.0.0, fact-store@1.0.0]
}
"#;
    let manifest = valang::compile(source, CompileOptions::system(LanguageProfile::Valle))?;
    let mut deployments = crate::deploy::planner::compile(
        "manifest",
        &manifest,
        &DeploymentConfig {
            worker_image: "registry.local/vworker:dev".into(),
            plan_bucket: "valle-plans".into(),
            minio_endpoint: "http://unused".into(),
            minio_region: "us-east-1".into(),
            minio_access_key: "development".into(),
            minio_secret_key: "development".into(),
            minio_allow_http: true,
        },
    )?;
    crate::deploy::planner::attach_native_services(
        &manifest,
        &mut deployments,
        &[fact_store_descriptor()?],
    )?;
    Ok(deployments.remove(0))
}

#[test]
fn a_service_runner_renders_vworker_beside_exactly_one_native_service() -> anyhow::Result<()> {
    let deployment = mixed_lane_deployment()?;
    let resources = render(&deployment, &kubernetes_config())?;
    let items = resources["items"].as_array().unwrap();

    let service_name = runner_workload_name(deployment.deployment_id, "fact-store");
    let service_runner = items
        .iter()
        .find(|item| item["kind"] == "Deployment" && item["metadata"]["name"] == *service_name)
        .expect("the service runner is rendered as a Deployment");
    let containers = service_runner["spec"]["template"]["spec"]["containers"]
        .as_array()
        .unwrap();
    assert_eq!(containers.len(), 2);
    assert_eq!(containers[0]["name"], "vworker");
    assert_eq!(containers[1]["name"], "service");
    for probe in ["startupProbe", "readinessProbe"] {
        assert_eq!(
            containers[0][probe]["exec"]["command"],
            json!(["vworker", "health", "--native-service-readiness"]),
            "service-lane {probe} must include the pod-local Sact readiness gate"
        );
    }
    assert_eq!(
        containers[0]["livenessProbe"]["exec"]["command"],
        json!(["vworker", "health"]),
        "a backend outage must not restart an otherwise live Vworker"
    );

    // Sact is pod-local and reached over localhost HTTP. It is not a NATS
    // client, so none of the messaging environment may reach it.
    let service_environment = containers[1]["env"].as_array().unwrap();
    assert!(
        !service_environment.iter().any(|entry| {
            let name = entry["name"].as_str().unwrap_or_default();
            name == "NATS_URL" || name.starts_with("VWORKER_")
        }),
        "the native service container must receive no NATS environment"
    );

    // The pooled system runner in the same world stays a single container.
    let system_name = runner_workload_name(deployment.deployment_id, "worker");
    let system_runner = items
        .iter()
        .find(|item| item["kind"] == "Deployment" && item["metadata"]["name"] == *system_name)
        .expect("the system runner is rendered as a Deployment");
    assert_eq!(
        system_runner["spec"]["template"]["spec"]["containers"]
            .as_array()
            .unwrap()
            .len(),
        1
    );

    // Nothing here is a standalone Pod, and nothing is a Service: Sact is
    // never addressable from outside its own pod.
    assert!(
        items
            .iter()
            .all(|item| item["kind"] == "Deployment" || item["kind"] == "ConfigMap")
    );
    Ok(())
}

#[test]
fn active_and_candidate_revisions_render_distinct_resource_names() -> anyhow::Result<()> {
    let active = mixed_lane_deployment()?;
    let candidate = mixed_lane_deployment()?;
    assert_eq!(active.world_id, candidate.world_id);
    assert_ne!(active.deployment_id, candidate.deployment_id);

    let names =
        |deployment: &crate::proto::deploy::DeploymentPlan| -> anyhow::Result<BTreeSet<String>> {
            Ok(render(deployment, &kubernetes_config())?["items"]
                .as_array()
                .unwrap()
                .iter()
                .map(|item| item["metadata"]["name"].as_str().unwrap().to_owned())
                .collect())
        };

    let active_names = names(&active)?;
    let candidate_names = names(&candidate)?;
    assert!(!active_names.is_empty());
    assert!(
        active_names.is_disjoint(&candidate_names),
        "two revisions of one world must not share any Kubernetes object name"
    );
    Ok(())
}
