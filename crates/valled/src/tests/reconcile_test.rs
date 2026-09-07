use std::sync::atomic::{AtomicBool, Ordering};

use clap::Parser as _;
use uuid::Uuid;

use crate::{
    cli::{Cli, Command},
    data::pgsql::pgpieces::runtime::{
        ReconcileReport, ReconciledDeployment, ReconciledRunner, UndeployReport,
    },
    deploy::runtime::{
        ExpectedInstance, InstanceProbe, PlanOnlyActuator, RunnerOutcome, RuntimeActuator,
        docker::container_name,
    },
    proto::deploy::DeploymentPlan,
};

fn parse(args: &[&str]) -> Result<Cli, clap::Error> {
    Cli::try_parse_from(args)
}

// ---------------------------------------------------------------------
// CLI argument parsing
// ---------------------------------------------------------------------

#[test]
fn undeploy_subcommand_parses_world_id() {
    let cli = parse(&["valled", "undeploy", "--world-id", "valled-demo"]).unwrap();
    let Some(Command::Undeploy(args)) = cli.command else {
        panic!("expected undeploy args");
    };
    assert_eq!(args.world_id, Some("valled-demo".into()));
    assert_eq!(args.deployment_id, None);
    assert_eq!(args.database_url, crate::cli::submit::DEFAULT_DATABASE_URL);
}

#[test]
fn undeploy_subcommand_parses_deployment_id() {
    let id = Uuid::now_v7();
    let id_str = id.to_string();
    let cli = parse(&["valled", "undeploy", "--deployment-id", &id_str]).unwrap();
    let Some(Command::Undeploy(args)) = cli.command else {
        panic!("expected undeploy args");
    };
    assert_eq!(args.world_id, None);
    assert_eq!(args.deployment_id, Some(id));
}

#[test]
fn undeploy_rejects_two_targets() {
    let id = Uuid::now_v7().to_string();
    assert!(
        parse(&[
            "valled",
            "undeploy",
            "--world-id",
            "demo",
            "--deployment-id",
            &id,
        ])
        .is_err()
    );
}

#[test]
fn reconcile_subcommand_defaults() {
    let cli = parse(&["valled", "reconcile"]).unwrap();
    let Some(Command::Reconcile(args)) = cli.command else {
        panic!("expected reconcile args");
    };
    assert_eq!(args.world_id, None);
    assert_eq!(args.deployment_id, None);
    assert_eq!(args.database_url, crate::cli::submit::DEFAULT_DATABASE_URL);
}

#[test]
fn reconcile_subcommand_parses_filters() {
    let id = Uuid::now_v7();
    let id_str = id.to_string();
    let cli = parse(&[
        "valled",
        "reconcile",
        "--world-id",
        "demo",
        "--deployment-id",
        &id_str,
    ])
    .unwrap();
    let Some(Command::Reconcile(args)) = cli.command else {
        panic!("expected reconcile args");
    };
    assert_eq!(args.world_id, Some("demo".into()));
    assert_eq!(args.deployment_id, Some(id));
}

// ---------------------------------------------------------------------
// Actuator contract tests
// ---------------------------------------------------------------------

#[tokio::test]
async fn plan_only_actuator_reconcile_and_undeploy() {
    let actuator = PlanOnlyActuator;
    assert_eq!(
        actuator.instance_name("my-world", "my-runner", 0),
        "valle-my-world-my-runner-0"
    );

    let probe = actuator
        .probe_instance(&ExpectedInstance {
            deployment_id: Uuid::nil(),
            world_id: "my-world".into(),
            runner_id: "my-runner".into(),
            replica: 0,
            plan_digest: None,
        })
        .await
        .unwrap();
    match probe {
        InstanceProbe::Failed { reason, .. } => {
            assert!(reason.contains("no runtime actuator"));
        }
        _ => panic!("expected failed probe on plan-only actuator"),
    }

    assert!(actuator.stop_world("my-world").await.is_ok());
}

#[test]
fn deterministic_container_names() {
    assert_eq!(container_name("demo", "extract", 0), "valle-demo-extract-0");
    assert_eq!(container_name("demo", "extract", 1), "valle-demo-extract-1");
}

// ---------------------------------------------------------------------
// Serialization tests
// ---------------------------------------------------------------------

#[test]
fn undeploy_report_serializes_cleanly() {
    let report = UndeployReport {
        world_id: Some("demo".into()),
        deployment_id: None,
        status: "stopped".into(),
        deployments_stopped: 1,
        instances_removed: 2,
    };
    let value = serde_json::to_value(&report).unwrap();
    assert_eq!(
        value,
        serde_json::json!({
            "world_id": "demo",
            "deployment_id": null,
            "status": "stopped",
            "deployments_stopped": 1,
            "instances_removed": 2
        })
    );
}

#[test]
fn reconcile_report_serializes_cleanly() {
    let dep_id = Uuid::parse_str("00000000-0000-0000-0000-000000000001").unwrap();
    let report = ReconcileReport {
        reconciled_deployments: 1,
        healthy_instances: 0,
        pending_instances: 0,
        failed_instances: 1,
        deployments: vec![ReconciledDeployment {
            deployment_id: dep_id,
            world_id: "demo".into(),
            status: "failed".into(),
            runners: vec![ReconciledRunner {
                runner_id: "csv".into(),
                status: "failed".into(),
                desired_replicas: 1,
                healthy_replicas: 0,
                last_error: Some("container does not exist".into()),
            }],
        }],
    };
    let value = serde_json::to_value(&report).unwrap();
    assert_eq!(
        value,
        serde_json::json!({
            "reconciled_deployments": 1,
            "healthy_instances": 0,
            "pending_instances": 0,
            "failed_instances": 1,
            "deployments": [{
                "deployment_id": "00000000-0000-0000-0000-000000000001",
                "world_id": "demo",
                "status": "failed",
                "runners": [{
                    "runner_id": "csv",
                    "status": "failed",
                    "desired_replicas": 1,
                    "healthy_replicas": 0,
                    "last_error": "container does not exist"
                }]
            }]
        })
    );
}

// ---------------------------------------------------------------------
// Database-backed reconciliation & undeploy tests
// ---------------------------------------------------------------------

struct MockActuator {
    healthy: AtomicBool,
}

#[async_trait::async_trait]
impl RuntimeActuator for MockActuator {
    fn kind(&self) -> &'static str {
        "mock"
    }

    async fn ensure_topology(&self, _deployment: &DeploymentPlan) -> anyhow::Result<()> {
        Ok(())
    }

    async fn apply(&self, _deployment: &DeploymentPlan) -> anyhow::Result<Vec<RunnerOutcome>> {
        Ok(Vec::new())
    }

    async fn stop(&self, _deployment_id: Uuid) -> anyhow::Result<()> {
        Ok(())
    }

    async fn stop_world(&self, _world_id: &str) -> anyhow::Result<()> {
        Ok(())
    }

    async fn probe_instance(&self, expected: &ExpectedInstance) -> anyhow::Result<InstanceProbe> {
        let instance_name =
            self.instance_name(&expected.world_id, &expected.runner_id, expected.replica);
        if self.healthy.load(Ordering::SeqCst) {
            Ok(InstanceProbe::Healthy {
                instance_id: format!("mock-id-{instance_name}"),
                instance_name,
            })
        } else {
            Ok(InstanceProbe::Failed {
                instance_name: instance_name.clone(),
                reason: format!("container `{instance_name}` does not exist"),
            })
        }
    }

    async fn prune_unexpected(
        &self,
        _deployment_id: Uuid,
        _expected_names: &[String],
    ) -> anyhow::Result<Vec<String>> {
        Ok(Vec::new())
    }

    fn instance_name(&self, world_id: &str, runner_id: &str, replica: u32) -> String {
        format!("valle-{world_id}-{runner_id}-{replica}")
    }
}

#[tokio::test]
#[ignore = "requires VALLED_TEST_DATABASE_URL"]
async fn reconcile_detects_missing_container_and_updates_postgres() {
    let url = std::env::var("VALLED_TEST_DATABASE_URL")
        .expect("VALLED_TEST_DATABASE_URL must be set for database tests");
    let repository = crate::cli::connect(&url).await.unwrap();

    let world_id = format!("test-world-{}", Uuid::now_v7());
    let deployment_id = Uuid::now_v7();
    let digest = format!("digest-{}", Uuid::now_v7());
    let runner_id = "worker-1";

    // 1. Insert a dummy manifest and deployment
    sqlx::query(
        "INSERT INTO system_manifests (digest, source_digest, source_size, manifest_size, manifest) \
         VALUES ($1, 'src', 10, 10, '{}')",
    )
    .bind(&digest)
    .execute(repository.pool())
    .await
    .unwrap();

    sqlx::query(
        "INSERT INTO system_manifest_systems (manifest_digest, system_id, ordinal) VALUES ($1, $2, 0)",
    )
    .bind(&digest)
    .bind(&world_id)
    .execute(repository.pool())
    .await
    .unwrap();

    sqlx::query(
        "INSERT INTO system_deployments (id, manifest_digest, system_id, tenant_id, target_cohort, status) \
         VALUES ($1, $2, $3, 'system', 'default', 'healthy')",
    )
    .bind(deployment_id)
    .bind(&digest)
    .bind(&world_id)
    .execute(repository.pool())
    .await
    .unwrap();

    sqlx::query(
        "INSERT INTO deployment_workers (deployment_id, manifest_digest, worker_id, worker_kind, minimum_replicas, maximum_replicas, desired_replicas, status) \
         VALUES ($1, $2, $3, 'runner', 1, 1, 1, 'healthy')",
    )
    .bind(deployment_id)
    .bind(&digest)
    .bind(runner_id)
    .execute(repository.pool())
    .await
    .unwrap();

    let instance_name = format!("valle-{world_id}-{runner_id}-0");
    sqlx::query(
        "INSERT INTO runtime_instances (deployment_id, worker_id, replica, runtime_kind, instance_id, instance_name) \
         VALUES ($1, $2, 0, 'mock', 'initial-id', $3)",
    )
    .bind(deployment_id)
    .bind(runner_id)
    .bind(&instance_name)
    .execute(repository.pool())
    .await
    .unwrap();

    // 2. Now simulate container deleted: mock actuator reports Failed
    let mock = MockActuator {
        healthy: AtomicBool::new(false),
    };

    let report = repository
        .reconcile_runtime(&mock, Some(&world_id), Some(deployment_id))
        .await
        .unwrap();

    assert_eq!(report.reconciled_deployments, 1);
    assert_eq!(report.healthy_instances, 0);
    assert_eq!(report.failed_instances, 1);
    assert_eq!(report.deployments[0].status, "failed");
    assert_eq!(report.deployments[0].runners[0].status, "failed");
    assert!(
        report.deployments[0].runners[0]
            .last_error
            .as_ref()
            .unwrap()
            .contains("does not exist")
    );

    // Verify database row for worker is failed
    let (worker_status, last_error): (String, Option<String>) = sqlx::query_as(
        "SELECT status, last_error FROM deployment_workers WHERE deployment_id = $1 AND worker_id = $2",
    )
    .bind(deployment_id)
    .bind(runner_id)
    .fetch_one(repository.pool())
    .await
    .unwrap();
    assert_eq!(worker_status, "failed");
    assert!(last_error.unwrap().contains("does not exist"));

    // Verify database row for deployment is failed
    let dep_status: String =
        sqlx::query_scalar("SELECT status FROM system_deployments WHERE id = $1")
            .bind(deployment_id)
            .fetch_one(repository.pool())
            .await
            .unwrap();
    assert_eq!(dep_status, "failed");

    // Verify runtime_instance row was removed
    let instance_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM runtime_instances WHERE deployment_id = $1 AND worker_id = $2",
    )
    .bind(deployment_id)
    .bind(runner_id)
    .fetch_one(repository.pool())
    .await
    .unwrap();
    assert_eq!(instance_count, 0);

    // 3. Now simulate container re-created/healthy: mock actuator reports Healthy
    mock.healthy.store(true, Ordering::SeqCst);
    let report = repository
        .reconcile_runtime(&mock, Some(&world_id), Some(deployment_id))
        .await
        .unwrap();

    assert_eq!(report.healthy_instances, 1);
    assert_eq!(report.deployments[0].status, "healthy");
    assert_eq!(report.deployments[0].runners[0].status, "healthy");
    assert_eq!(report.deployments[0].runners[0].last_error, None);

    let instance_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM runtime_instances WHERE deployment_id = $1 AND worker_id = $2",
    )
    .bind(deployment_id)
    .bind(runner_id)
    .fetch_one(repository.pool())
    .await
    .unwrap();
    assert_eq!(instance_count, 1);

    // 4. Test undeploy_world
    let undeploy_report = repository.undeploy_world(&world_id).await.unwrap();
    assert_eq!(undeploy_report.status, "stopped");
    assert_eq!(undeploy_report.deployments_stopped, 1);
    assert_eq!(undeploy_report.instances_removed, 1);

    let dep_status: String =
        sqlx::query_scalar("SELECT status FROM system_deployments WHERE id = $1")
            .bind(deployment_id)
            .fetch_one(repository.pool())
            .await
            .unwrap();
    assert_eq!(dep_status, "stopped");

    let worker_status: String = sqlx::query_scalar(
        "SELECT status FROM deployment_workers WHERE deployment_id = $1 AND worker_id = $2",
    )
    .bind(deployment_id)
    .bind(runner_id)
    .fetch_one(repository.pool())
    .await
    .unwrap();
    assert_eq!(worker_status, "stopped");

    let instance_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM runtime_instances WHERE deployment_id = $1 AND worker_id = $2",
    )
    .bind(deployment_id)
    .bind(runner_id)
    .fetch_one(repository.pool())
    .await
    .unwrap();
    assert_eq!(instance_count, 0);

    // 5. Subsequent reconciliation skips stopped deployment
    let after_undeploy = repository
        .reconcile_runtime(&mock, Some(&world_id), Some(deployment_id))
        .await
        .unwrap();
    assert_eq!(after_undeploy.reconciled_deployments, 0);
}
