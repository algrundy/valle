//! Live integration test verifying Docker and NATS reconciliation and undeploy.
//!
//! Marked `#[ignore]` so standard `cargo test` does not require a live
//! Docker daemon, NATS server, MinIO, or PostgreSQL.
//! Run explicitly with:
//! `cargo test --test docker_nats_reconcile -- --ignored`
use uuid::Uuid;
use valang::{CompileOptions, LanguageProfile};
use valle_core::plans::InputTransport;
use valled::{
    deploy::{
        planner,
        runtime::{
            ExpectedInstance, InstanceProbe, RuntimeActuator,
            docker::{
                AUDIT_STREAM, COMMANDS_STREAM, DEAD_LETTER_STREAM, DockerActuator,
                DockerRuntimeConfig, RUNS_STREAM,
            },
        },
    },
    proto::{deploy::DeploymentConfig, domain::ValangSubmission},
};

fn live_deployment_config() -> DeploymentConfig {
    DeploymentConfig {
        worker_image: std::env::var("VALLE_WORKER_IMAGE")
            .unwrap_or_else(|_| "valle/vworker:dev".into()),
        plan_bucket: "valle-plans".into(),
        minio_endpoint: std::env::var("VALLE_CONTAINER_MINIO_ENDPOINT")
            .unwrap_or_else(|_| "http://minio:9000".into()),
        minio_region: "us-east-1".into(),
        minio_access_key: std::env::var("MINIO_ACCESS_KEY")
            .unwrap_or_else(|_| "development".into()),
        minio_secret_key: std::env::var("MINIO_SECRET_KEY")
            .unwrap_or_else(|_| "development".into()),
        minio_allow_http: true,
    }
}

#[tokio::test]
#[ignore = "requires live Docker, NATS, and PostgreSQL"]
async fn test_live_docker_nats_lifecycle() -> anyhow::Result<()> {
    let db_url = std::env::var("VALLED_TEST_DATABASE_URL")
        .or_else(|_| std::env::var("DATABASE_URL"))
        .unwrap_or_else(|_| "postgres://valle:valle@127.0.0.1:5432/valle".into());
    let repository = valled::cli::connect(&db_url).await?;

    let docker_config = DockerRuntimeConfig::from_environment()?;
    let actuator = DockerActuator::connect(docker_config.clone()).await?;

    let world_name = format!("testlive{}", Uuid::now_v7().simple());
    let source = format!(
        r#"
system worker {{
  version: 1.0.0
  reads: [raw]
  writes: [processed]
  run-on: worker
}}
world {world_name} {{
  version: 1.0.0
  systems: [worker@1.0.0]
}}
"#
    );

    // 1. Deploy a small world
    let manifest = valang::compile(&source, CompileOptions::system(LanguageProfile::Valle))?;
    let digest = format!("digest-{}", Uuid::now_v7());
    let mut deployments = planner::compile(&digest, &manifest, &live_deployment_config())?;
    assert_eq!(deployments.len(), 1);
    let deployment = &mut deployments[0];
    let deployment_id = deployment.deployment_id;

    let submission = ValangSubmission {
        id: Uuid::now_v7(),
        source: source.clone(),
        source_digest: digest.clone(),
        profile: "valle".into(),
        author_plane: "test".into(),
        tenant_id: Some("system".into()),
        submitted_by: "test-runner".into(),
    };

    let claimed_until = chrono::Utc::now() + chrono::Duration::minutes(5);
    repository
        .stage_manifest_deployments(
            &submission,
            &digest,
            &manifest,
            &[deployment.clone()],
            claimed_until,
        )
        .await?;

    actuator.ensure_topology(deployment).await?;
    let outcomes = actuator.apply(deployment).await?;
    assert!(!outcomes.is_empty());
    for outcome in &outcomes {
        repository
            .record_runner_outcome(deployment_id, actuator.kind(), outcome)
            .await?;
    }
    repository
        .record_deployment_runtime_status(deployment_id, "healthy")
        .await?;
    repository
        .promote_manifest_deployments(submission.id, &digest, &[deployment.clone()])
        .await?;

    // 2. Confirm worker container exists and is healthy
    let runner = &deployment.runners[0];
    let expected = ExpectedInstance {
        deployment_id,
        world_id: deployment.world_id.clone(),
        runner_id: runner.plan.tram_id.clone(),
        replica: 0,
        target_replicas: runner.replicas.baseline,
        plan_digest: Some(runner.object.digest().hex().to_owned()),
    };
    let probe = actuator.probe_instance(&expected).await?;
    assert!(matches!(probe, InstanceProbe::Healthy { .. }));

    // 3. Confirm durable NATS consumer exists on VALLE_RUNS
    let nats_client = async_nats::connect(&docker_config.control_nats_url)
        .await
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    let js = async_nats::jetstream::new(nats_client);
    let runs_stream = js
        .get_stream(RUNS_STREAM)
        .await
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    let consumer_name = match &runner.plan.transport.input {
        InputTransport::Nats { consumer, .. } => consumer.clone(),
        _ => panic!("expected NATS input transport"),
    };
    assert!(
        runs_stream.consumer_info(&consumer_name).await.is_ok(),
        "durable consumer should exist"
    );

    // 4. Manually remove the container
    let container_name = actuator.instance_name(deployment_id, &runner.plan.tram_id, 0);
    tokio::process::Command::new("docker")
        .args(["rm", "--force", &container_name])
        .output()
        .await?;

    // 5 & 6. Run reconciliation and confirm container is recreated
    let reconcile_report = repository
        .reconcile_runtime(&actuator, Some(&deployment.world_id), Some(deployment_id))
        .await?;
    assert_eq!(reconcile_report.deployments[0].status, "healthy");
    let probe = actuator.probe_instance(&expected).await?;
    assert!(matches!(probe, InstanceProbe::Healthy { .. }));

    // 7. Start an extra Valle-labeled container for the deployment
    let extra_name = format!("valle-{world_name}-extra-99");
    let dep_id_str = deployment_id.to_string();
    tokio::process::Command::new("docker")
        .args([
            "run",
            "--detach",
            "--name",
            &extra_name,
            "--label",
            "valle.dev/managed-by=valled",
            "--label",
            &format!("valle.dev/deployment-id={dep_id_str}"),
            &deployment.container.image,
            "sleep",
            "300",
        ])
        .output()
        .await?;

    // 8 & 9. Run reconciliation and confirm the extra container is removed
    let reconcile_report = repository
        .reconcile_runtime(&actuator, Some(&deployment.world_id), Some(deployment_id))
        .await?;
    assert_eq!(reconcile_report.deployments[0].status, "healthy");

    let inspect_extra = tokio::process::Command::new("docker")
        .args(["inspect", &extra_name])
        .output()
        .await?;
    assert!(
        !inspect_extra.status.success(),
        "extra container should have been removed"
    );

    // 10 & 11. Request undeploy and run reconciliation
    repository
        .request_undeploy_deployment(deployment_id)
        .await?;
    let reconcile_report = repository
        .reconcile_runtime(&actuator, Some(&deployment.world_id), Some(deployment_id))
        .await?;
    assert_eq!(reconcile_report.deployments[0].status, "stopped");

    // 12. Confirm no deployment containers remain
    let probe = actuator.probe_instance(&expected).await?;
    assert!(matches!(probe, InstanceProbe::Failed { .. }));

    let consumer_check = runs_stream.consumer_info(&consumer_name).await;
    assert!(
        consumer_check.is_err(),
        "durable consumer should have been deleted"
    );

    // 14. Confirm shared streams still exist
    assert!(js.get_stream(RUNS_STREAM).await.is_ok());
    assert!(js.get_stream(COMMANDS_STREAM).await.is_ok());
    assert!(js.get_stream(DEAD_LETTER_STREAM).await.is_ok());
    assert!(js.get_stream(AUDIT_STREAM).await.is_ok());

    // 15 & 16. Run undeploy and reconciliation again; confirm second run is a no-op
    let req_repeat = repository
        .request_undeploy_deployment(deployment_id)
        .await?;
    assert_eq!(req_repeat.status, "stopped");
    let reconcile_repeat = repository
        .reconcile_runtime(&actuator, Some(&deployment.world_id), Some(deployment_id))
        .await?;
    assert_eq!(reconcile_repeat.reconciled_deployments, 0);
    assert!(reconcile_repeat.deployments.is_empty());

    // 17. Confirm PostgreSQL reports stopped
    let (desired_state, status): (String, String) =
        sqlx::query_as("SELECT desired_state, status FROM system_deployments WHERE id = $1")
            .bind(deployment_id)
            .fetch_one(repository.pool())
            .await?;
    assert_eq!(desired_state, "stopped");
    assert_eq!(status, "stopped");

    Ok(())
}
