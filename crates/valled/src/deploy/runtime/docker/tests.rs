use uuid::Uuid;

use crate::deploy::runtime::{
    docker::{
        actuate::DockerActuator,
        aux::{container_name, verify_managed_labels},
        config::DockerRuntimeConfig,
        env::{EnvironmentFile, WorkerEnvironment},
        proto::{
            LABEL_DEPLOYMENT, LABEL_MANAGED_BY, LABEL_PLAN_DIGEST, LABEL_REPLICA, LABEL_RUNNER,
            LABEL_WORLD, MANAGED_BY,
        },
    },
    proto::ExpectedInstance,
    proto::RunnerHealth,
};

fn expected_instance() -> ExpectedInstance {
    ExpectedInstance {
        deployment_id: Uuid::parse_str("00000000-0000-0000-0000-000000000001").unwrap(),
        world_id: "demo".into(),
        runner_id: "extract".into(),
        replica: 0,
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
