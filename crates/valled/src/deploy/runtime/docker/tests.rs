use uuid::Uuid;
use valang::{CompileOptions, LanguageProfile};

use crate::deploy::runtime::{
    docker::{
        actuate::DockerActuator,
        aux::{container_name, verify_managed_labels},
        config::DockerRuntimeConfig,
        env::{EnvironmentFile, WorkerEnvironment, service_identity_mount},
        proto::{
            LABEL_DEPLOYMENT, LABEL_MANAGED_BY, LABEL_PLAN_DIGEST, LABEL_REPLICA, LABEL_RUNNER,
            LABEL_WORLD, MANAGED_BY,
        },
    },
    proto::ExpectedInstance,
    proto::RunnerHealth,
};
use crate::{
    deploy::planner,
    proto::{
        deploy::DeploymentConfig,
        security::{EnvelopeAlgorithm, EnvelopeContext, SealedResourceEnvelope},
    },
};

fn expected_instance() -> ExpectedInstance {
    ExpectedInstance {
        deployment_id: Uuid::parse_str("00000000-0000-0000-0000-000000000001").unwrap(),
        world_id: "demo".into(),
        runner_id: "extract".into(),
        replica: 0,
        target_replicas: 1,
        plan_digest: Some("abc123".into()),
    }
}

#[test]
fn container_names_are_deterministic_and_dns_safe() {
    let deployment_id = Uuid::parse_str("01a0899b-a20a-7300-ae40-730ee4e6704b").unwrap();
    assert_eq!(
        container_name(deployment_id, "documents", 0),
        format!("valle-{}-documents-0", deployment_id.simple())
    );
    // Same inputs, same name — this is what makes re-applying a
    // deployment converge instead of accumulating containers.
    assert_eq!(
        container_name(deployment_id, "documents", 0),
        container_name(deployment_id, "documents", 0)
    );
    assert_ne!(
        container_name(deployment_id, "documents", 0),
        container_name(deployment_id, "documents", 1)
    );
}

#[test]
fn container_names_change_with_the_deployment() {
    let first = Uuid::parse_str("01a0899b-a20a-7300-ae40-730ee4e6704b").unwrap();
    let second = Uuid::parse_str("01a0899b-a20a-7300-ae40-730ee4e6704c").unwrap();
    assert_ne!(
        container_name(first, "documents", 0),
        container_name(second, "documents", 0)
    );
}

#[test]
fn an_environment_value_with_a_line_break_is_rejected() {
    let environment = WorkerEnvironment::from_values(std::collections::BTreeMap::from([(
        "VWORKER_DESCRIPTOR_KEYS_JSON".to_owned(),
        "{\n\"key\":\"value\"}".to_owned(),
    )]));
    assert!(EnvironmentFile::write("test", &environment).is_err());
}

#[test]
fn an_environment_file_is_removed_on_drop() -> anyhow::Result<()> {
    let environment = WorkerEnvironment::from_values(std::collections::BTreeMap::from([(
        "A".to_owned(),
        "b".to_owned(),
    )]));
    let file = EnvironmentFile::write("drop-test", &environment)?;
    let path = file.path.clone();
    assert!(path.exists());
    drop(file);
    assert!(!path.exists());
    Ok(())
}

#[test]
fn managed_labels_must_match_the_expected_deployment() {
    let expected = expected_instance();
    let inspected = serde_json::json!({
        "Config": {"Labels": {
            LABEL_MANAGED_BY: MANAGED_BY,
            LABEL_DEPLOYMENT: expected.deployment_id.to_string(),
            LABEL_WORLD: expected.world_id,
            LABEL_RUNNER: expected.runner_id,
            LABEL_REPLICA: expected.replica.to_string(),
            LABEL_PLAN_DIGEST: expected.plan_digest,
        }}
    });
    assert!(verify_managed_labels(&inspected, &expected_instance()).is_ok());

    let mut wrong = inspected;
    wrong["Config"]["Labels"][LABEL_DEPLOYMENT] = serde_json::json!(Uuid::nil().to_string());
    let error = verify_managed_labels(&wrong, &expected_instance()).unwrap_err();
    assert!(error.contains("ownership mismatch"));
}

#[tokio::test]
async fn container_removal_failure_is_not_silently_ignored() {
    let mut config = DockerRuntimeConfig::control_from_environment();
    config.docker_binary = "false".into();
    let actuator = DockerActuator {
        config,
        jetstream: None,
    };
    let error = actuator
        .remove(&["managed-container".into()])
        .await
        .unwrap_err();
    assert!(
        error
            .to_string()
            .contains("could not remove managed container")
    );
}

#[test]
fn health_maps_to_recorded_status() {
    assert_eq!(RunnerHealth::Healthy.status(), "healthy");
    assert_eq!(RunnerHealth::Healthy.reason(), None);

    let failed = RunnerHealth::failed("image is missing");
    assert_eq!(failed.status(), "failed");
    assert_eq!(failed.reason(), Some("image is missing"));
}

#[test]
fn sealed_service_configuration_becomes_safe_worker_environment() -> anyhow::Result<()> {
    let manifest = valang::compile(
        r#"
system fact-store {
 version: 1.0.0
 uses: valle:fact-store@1.0.0
 lane: service
 reads: [facts]
}
world demo { version: 1.0.0
 systems: [fact-store@1.0.0] }
"#,
        CompileOptions::system(LanguageProfile::Valle),
    )?;
    let mut deployments = planner::compile(
        "manifest",
        &manifest,
        &DeploymentConfig {
            worker_image: "valle/vworker:test".into(),
            plan_bucket: "valle-plans".into(),
            minio_endpoint: "http://unused".into(),
            minio_region: "us-east-1".into(),
            minio_access_key: "development".into(),
            minio_secret_key: "development".into(),
            minio_allow_http: true,
        },
    )?;
    let deployment = &mut deployments[0];
    {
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
    }
    let runner = &deployment.runners[0];
    let mut config = DockerRuntimeConfig::control_from_environment();
    config.clickhouse_url = Some("clickhouse://must-not-leak".into());
    let instance_name = "valle-test-service";
    let environment = WorkerEnvironment::new(&config, deployment, runner, instance_name, 0)?;

    assert_eq!(environment.get("VWORKER_RUNTIME_LANE"), Some("service"));
    assert_eq!(environment.get("VWORKER_SERVICE_ID"), Some("fact-store"));
    assert!(environment.get("VWORKER_SEALED_RESOURCES_JSON").is_some());
    assert_eq!(environment.get("VWORKER_CLICKHOUSE_URL"), None);
    assert_eq!(environment.get("VWORKER_POSTGRES_URL"), None);

    let error = service_identity_mount(&config, runner)
        .expect_err("a sealed service must fail closed without its identity mount");
    assert!(error.to_string().contains("VALLED_SERVICE_IDENTITY_FILE"));
    Ok(())
}
