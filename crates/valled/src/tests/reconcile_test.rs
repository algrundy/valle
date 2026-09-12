use std::{
    collections::HashSet,
    sync::atomic::{AtomicBool, AtomicUsize, Ordering},
};

use clap::Parser as _;
use uuid::Uuid;

use crate::{
    cli::{Cli, Command},
    data::pgsql::pgpieces::runtime::{
        ReconcileReport, ReconciledDeployment, ReconciledRunner, UndeployReport,
    },
    deploy::runtime::{
        ExpectedInstance, InstanceProbe, PlanOnlyActuator, RunnerInstance, RunnerOutcome,
        RuntimeActuator, docker::container_name,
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
    let deployment_id = Uuid::nil();
    assert_eq!(
        actuator.instance_name(deployment_id, "my-runner", 0),
        format!("valle-{}-my-runner-0", deployment_id.simple())
    );

    let probe = actuator
        .probe_instance(&ExpectedInstance {
            deployment_id: Uuid::nil(),
            world_id: "my-world".into(),
            runner_id: "my-runner".into(),
            replica: 0,
            target_replicas: 1,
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
}

#[test]
fn deterministic_container_names() {
    let deployment_id = Uuid::parse_str("01a0899b-a20a-7300-ae40-730ee4e6704b").unwrap();
    assert_eq!(
        container_name(deployment_id, "extract", 0),
        format!("valle-{}-extract-0", deployment_id.simple())
    );
    assert_eq!(
        container_name(deployment_id, "extract", 1),
        format!("valle-{}-extract-1", deployment_id.simple())
    );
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
        requested: true,
        completed: true,
        instances_removed: vec!["valle-demo-extract-0".into()],
        consumers_removed: vec!["vworker-demo-extract".into()],
        error: None,
    };
    let value = serde_json::to_value(&report).unwrap();
    assert_eq!(
        value,
        serde_json::json!({
            "world_id": "demo",
            "status": "stopped",
            "requested": true,
            "completed": true,
            "instances_removed": ["valle-demo-extract-0"],
            "consumers_removed": ["vworker-demo-extract"]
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
        orphaned_instances_removed: Vec::new(),
        deployments: vec![ReconciledDeployment {
            deployment_id: dep_id,
            world_id: "demo".into(),
            desired_state: "running".into(),
            status: "failed".into(),
            cleanup: None,
            last_error: None,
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
                "desired_state": "running",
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

#[test]
fn deployment_plan_round_trips_at_the_bumped_schema_version() -> anyhow::Result<()> {
    let source = r#"
system worker {
  version: 1.0.0
  uses: valle:worker@1.0.0
  match: { all: [raw] }
  reads: [raw]
  writes: [processed]
  run-on: worker
  runtime: {
      concurrency: 2
      replicas: {
          baseline: 3
          elasticity: { down: 1, up: 2 }
      }
  }
}
world demo {
  version: 1.0.0
  systems: [worker@1.0.0]
}
"#;
    let manifest = valang::compile(
        source,
        valang::CompileOptions::system(valang::LanguageProfile::Valle),
    )?;
    let deployments = crate::deploy::planner::compile(
        "digest",
        &manifest,
        &crate::proto::deploy::DeploymentConfig {
            worker_image: "registry.local/vworker:dev".into(),
            plan_bucket: "valle-plans".into(),
            minio_endpoint: "http://unused".into(),
            minio_region: "us-east-1".into(),
            minio_access_key: "development".into(),
            minio_secret_key: "development".into(),
            minio_allow_http: true,
        },
    )?;
    let deployment = &deployments[0];
    assert_eq!(deployment.schema_version, 5);
    assert_eq!(deployment.runners[0].plan.schema_version, 7);

    let encoded = serde_json::to_string(deployment)?;
    let restored: DeploymentPlan = serde_json::from_str(&encoded)?;
    assert_eq!(&restored, deployment);
    Ok(())
}

#[test]
fn schema_four_deployment_plan_replica_bounds_are_migrated_on_read() -> anyhow::Result<()> {
    let source = r#"
system worker {
  version: 1.0.0
  uses: valle:worker@1.0.0
  match: { all: [raw] }
  reads: [raw]
  writes: [processed]
  run-on: worker
}
world demo {
  version: 1.0.0
  systems: [worker@1.0.0]
}
"#;
    let manifest = valang::compile(
        source,
        valang::CompileOptions::system(valang::LanguageProfile::Valle),
    )?;
    let deployment = crate::deploy::planner::compile(
        "digest",
        &manifest,
        &crate::proto::deploy::DeploymentConfig {
            worker_image: "registry.local/vworker:dev".into(),
            plan_bucket: "valle-plans".into(),
            minio_endpoint: "http://unused".into(),
            minio_region: "us-east-1".into(),
            minio_access_key: "development".into(),
            minio_secret_key: "development".into(),
            minio_allow_http: true,
        },
    )?
    .remove(0);

    let mut encoded = serde_json::to_value(deployment)?;
    encoded["schema_version"] = serde_json::json!(4);
    let runner = encoded["runners"][0]
        .as_object_mut()
        .expect("serialized runner is an object");
    runner.remove("replicas");
    runner.insert("minimum_replicas".into(), serde_json::json!(1));
    runner.insert("maximum_replicas".into(), serde_json::json!(5));
    runner.insert("desired_replicas".into(), serde_json::json!(3));

    let restored: DeploymentPlan = serde_json::from_value(encoded)?;
    let replicas = &restored.runners[0].replicas;
    assert_eq!(replicas.baseline, 3);
    assert_eq!(replicas.minimum()?, 1);
    assert_eq!(replicas.maximum()?, 5);

    let serialized_again = serde_json::to_value(restored)?;
    let runner = &serialized_again["runners"][0];
    assert!(runner.get("replicas").is_some());
    assert!(runner.get("minimum_replicas").is_none());
    assert!(runner.get("maximum_replicas").is_none());
    assert!(runner.get("desired_replicas").is_none());
    Ok(())
}

// ---------------------------------------------------------------------
// Database-backed reconciliation & undeploy tests
// ---------------------------------------------------------------------

#[derive(Default)]
struct MockActuator {
    healthy: AtomicBool,
    healthy_replicas: std::sync::Arc<std::sync::Mutex<HashSet<u32>>>,
    repair_succeeds: AtomicBool,
    apply_calls: AtomicUsize,
    repaired: std::sync::Arc<std::sync::Mutex<Vec<(String, u32)>>>,
    fail_cleanup: AtomicBool,
    /// Defaults to `false` (not yet drained) — a mock actuator should never
    /// silently report a deployment drained unless a test says so.
    drained: AtomicBool,
    cleaned_up: std::sync::Arc<std::sync::Mutex<Vec<Uuid>>>,
    pruned: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
    orphans_removed: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
}

#[async_trait::async_trait]
impl RuntimeActuator for MockActuator {
    fn kind(&self) -> &'static str {
        "mock"
    }

    async fn ensure_topology(&self, _deployment: &DeploymentPlan) -> anyhow::Result<()> {
        Ok(())
    }

    async fn apply(&self, deployment: &DeploymentPlan) -> anyhow::Result<Vec<RunnerOutcome>> {
        self.apply_calls.fetch_add(1, Ordering::SeqCst);
        Ok(deployment
            .runners
            .iter()
            .map(|r| RunnerOutcome {
                runner_id: r.plan.tram_id.clone(),
                health: if self.healthy.load(Ordering::SeqCst) {
                    crate::deploy::runtime::RunnerHealth::Healthy
                } else {
                    crate::deploy::runtime::RunnerHealth::failed("mock apply failed")
                },
                instances: (0..r.replicas.baseline)
                    .map(|replica| crate::deploy::runtime::RunnerInstance {
                        replica,
                        instance_id: format!("mock-id-{}-{replica}", r.plan.tram_id),
                        instance_name: self.instance_name(
                            deployment.deployment_id,
                            &r.plan.tram_id,
                            replica,
                        ),
                    })
                    .collect(),
            })
            .collect())
    }

    async fn cleanup(
        &self,
        deployment: &DeploymentPlan,
    ) -> anyhow::Result<crate::deploy::runtime::RuntimeCleanup> {
        if self.fail_cleanup.load(Ordering::SeqCst) {
            anyhow::bail!("mock cleanup failed intentionally");
        }
        self.cleaned_up
            .lock()
            .unwrap()
            .push(deployment.deployment_id);
        let instances = deployment
            .runners
            .iter()
            .flat_map(|r| {
                (0..r.replicas.baseline).map(|replica| {
                    self.instance_name(deployment.deployment_id, &r.plan.tram_id, replica)
                })
            })
            .collect::<Vec<_>>();
        let consumers = deployment
            .runners
            .iter()
            .filter_map(|r| match &r.plan.transport.input {
                valle_core::plans::InputTransport::Nats { consumer, .. } => Some(consumer.clone()),
                _ => None,
            })
            .collect();
        Ok(crate::deploy::runtime::RuntimeCleanup {
            instances_removed: instances,
            consumers_removed: consumers,
        })
    }

    async fn drain_status(
        &self,
        _deployment: &DeploymentPlan,
    ) -> anyhow::Result<crate::deploy::runtime::DrainStatus> {
        Ok(crate::deploy::runtime::DrainStatus {
            drained: self.drained.load(Ordering::SeqCst),
            runners: Vec::new(),
        })
    }

    async fn probe_instance(&self, expected: &ExpectedInstance) -> anyhow::Result<InstanceProbe> {
        let instance_name = self.instance_name(
            expected.deployment_id,
            &expected.runner_id,
            expected.replica,
        );
        if self.healthy.load(Ordering::SeqCst)
            || self
                .healthy_replicas
                .lock()
                .unwrap()
                .contains(&expected.replica)
        {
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

    async fn repair_instance(
        &self,
        _deployment: &DeploymentPlan,
        expected: &ExpectedInstance,
    ) -> anyhow::Result<RunnerInstance> {
        self.repaired
            .lock()
            .unwrap()
            .push((expected.runner_id.clone(), expected.replica));
        anyhow::ensure!(
            self.repair_succeeds.load(Ordering::SeqCst),
            "mock surgical repair failed"
        );
        Ok(RunnerInstance {
            replica: expected.replica,
            instance_id: format!("repaired-{}-{}", expected.runner_id, expected.replica),
            instance_name: self.instance_name(
                expected.deployment_id,
                &expected.runner_id,
                expected.replica,
            ),
        })
    }

    async fn prune_unexpected(
        &self,
        _deployment_id: Uuid,
        _expected_names: &[String],
    ) -> anyhow::Result<Vec<String>> {
        let pruned = self.pruned.lock().unwrap().clone();
        Ok(pruned)
    }

    async fn sweep_orphans(
        &self,
        _active_deployments: &std::collections::HashSet<Uuid>,
    ) -> anyhow::Result<Vec<String>> {
        let removed = self.orphans_removed.lock().unwrap().clone();
        Ok(removed)
    }

    fn instance_name(&self, deployment_id: Uuid, runner_id: &str, replica: u32) -> String {
        format!("valle-{}-{runner_id}-{replica}", deployment_id.simple())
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
        "INSERT INTO system_deployments (id, manifest_digest, system_id, tenant_id, target_cohort, desired_state, activation_state, status, revision) \
         VALUES ($1, $2, $3, 'system', 'default', 'running', 'active', 'healthy', 1)",
    )
    .bind(deployment_id)
    .bind(&digest)
    .bind(&world_id)
    .execute(repository.pool())
    .await
    .unwrap();

    sqlx::query(
        "INSERT INTO deployment_workers (deployment_id, manifest_digest, worker_id, worker_kind, minimum_replicas, baseline_replicas, maximum_replicas, desired_replicas, status) \
         VALUES ($1, $2, $3, 'runner', 1, 1, 1, 1, 'healthy')",
    )
    .bind(deployment_id)
    .bind(&digest)
    .bind(runner_id)
    .execute(repository.pool())
    .await
    .unwrap();

    let instance_name = format!("valle-{}-{runner_id}-0", deployment_id.simple());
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
        ..Default::default()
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

    // 4. Request undeploy and let reconciliation perform runtime cleanup
    let undeploy_request = repository.request_undeploy_world(&world_id).await.unwrap();
    assert_eq!(undeploy_request.status, "stopping");
    let undeploy_report = repository
        .reconcile_runtime(&mock, Some(&world_id), Some(deployment_id))
        .await
        .unwrap();
    assert_eq!(undeploy_report.deployments[0].status, "stopped");
    assert_eq!(mock.cleaned_up.lock().unwrap().as_slice(), &[deployment_id]);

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

#[tokio::test]
#[ignore = "requires VALLED_TEST_DATABASE_URL"]
async fn reconciliation_repairs_only_failed_replicas() {
    let url = std::env::var("VALLED_TEST_DATABASE_URL")
        .expect("VALLED_TEST_DATABASE_URL must be set for database tests");
    let repository = crate::cli::connect(&url).await.unwrap();
    let world_id = format!("test-surgical-repair-{}", Uuid::now_v7());
    let source = format!(
        r#"
system worker {{
  version: 1.0.0
  reads: [raw]
  writes: [processed]
  run-on: worker
}}
world {world_id} {{
  version: 1.0.0
  systems: [worker@1.0.0]
}}
"#
    );
    let manifest = valang::compile(
        &source,
        valang::CompileOptions::system(valang::LanguageProfile::Valle),
    )
    .unwrap();
    let digest = repository
        .component_manifest(&source, &manifest)
        .await
        .unwrap();
    let config = crate::proto::deploy::DeploymentConfig {
        worker_image: "valle/vworker:test".into(),
        plan_bucket: "valle-plans".into(),
        minio_endpoint: "http://unused".into(),
        minio_region: "us-east-1".into(),
        minio_access_key: "development".into(),
        minio_secret_key: "development".into(),
        minio_allow_http: true,
    };
    let mut deployment = crate::deploy::planner::compile(&digest, &manifest, &config)
        .unwrap()
        .remove(0);
    // Baseline stays 1; widen upward elasticity so the live desired target
    // (2, recorded only in PostgreSQL below) falls inside the policy band.
    deployment.runners[0].replicas.elasticity.up = 1;
    let deployment_id = deployment.deployment_id;
    let runner = &deployment.runners[0];

    sqlx::query(
        "INSERT INTO system_deployments \
         (id, manifest_digest, system_id, tenant_id, deployment_plan, revision, \
          target_cohort, desired_state, activation_state, status) \
         VALUES ($1, $2, $3, 'system', $4, 1, 'default', 'running', 'active', 'healthy')",
    )
    .bind(deployment_id)
    .bind(&digest)
    .bind(&world_id)
    .bind(sqlx::types::Json(&deployment))
    .execute(repository.pool())
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO deployment_workers \
         (deployment_id, manifest_digest, worker_id, worker_kind, minimum_replicas, \
          baseline_replicas, maximum_replicas, desired_replicas, plan_digest, status) \
         VALUES ($1, $2, $3, 'runner', 1, 1, 2, 2, $4, 'healthy')",
    )
    .bind(deployment_id)
    .bind(&digest)
    .bind(&runner.plan.tram_id)
    .bind(runner.object.digest().hex())
    .execute(repository.pool())
    .await
    .unwrap();

    let mock = MockActuator {
        healthy_replicas: std::sync::Arc::new(std::sync::Mutex::new(HashSet::from([0]))),
        repair_succeeds: AtomicBool::new(true),
        ..Default::default()
    };
    let report = repository
        .reconcile_runtime(&mock, Some(&world_id), Some(deployment_id))
        .await
        .unwrap();

    assert_eq!(mock.apply_calls.load(Ordering::SeqCst), 0);
    assert_eq!(
        mock.repaired.lock().unwrap().as_slice(),
        &[(runner.plan.tram_id.clone(), 1)]
    );
    assert_eq!(report.healthy_instances, 2);
    assert_eq!(report.failed_instances, 0);
    assert_eq!(report.deployments[0].status, "healthy");
    assert_eq!(report.deployments[0].runners[0].healthy_replicas, 2);
}

#[tokio::test]
#[ignore = "requires VALLED_TEST_DATABASE_URL"]
async fn undeploy_phased_lifecycle_and_failure_retry() {
    let url = std::env::var("VALLED_TEST_DATABASE_URL")
        .expect("VALLED_TEST_DATABASE_URL must be set for database tests");
    let repository = crate::cli::connect(&url).await.unwrap();

    let world_id = format!("test-phased-{}", Uuid::now_v7());
    let deployment_id = Uuid::now_v7();
    let digest = format!("digest-{}", Uuid::now_v7());

    // Insert deployment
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
        "INSERT INTO system_deployments (id, manifest_digest, system_id, tenant_id, target_cohort, desired_state, activation_state, status, revision) \
         VALUES ($1, $2, $3, 'system', 'default', 'running', 'active', 'healthy', 1)",
    )
    .bind(deployment_id)
    .bind(&digest)
    .bind(&world_id)
    .execute(repository.pool())
    .await
    .unwrap();

    sqlx::query(
        "INSERT INTO deployment_workers (deployment_id, manifest_digest, worker_id, worker_kind, minimum_replicas, baseline_replicas, maximum_replicas, desired_replicas, status) \
         VALUES ($1, $2, 'w1', 'runner', 1, 1, 1, 1, 'healthy')",
    )
    .bind(deployment_id)
    .bind(&digest)
    .execute(repository.pool())
    .await
    .unwrap();

    sqlx::query(
        "INSERT INTO runtime_instances (deployment_id, worker_id, replica, runtime_kind, instance_id, instance_name) \
         VALUES ($1, 'w1', 0, 'mock', 'i1', 'valle-inst-0')",
    )
    .bind(deployment_id)
    .execute(repository.pool())
    .await
    .unwrap();

    // 1. Request undeploy records desired_state = stopped, status = stopping before cleanup begins
    let req = repository
        .request_undeploy_deployment(deployment_id)
        .await
        .unwrap();
    assert_eq!(req.status, "stopping");

    let (desired_state, status): (String, String) =
        sqlx::query_as("SELECT desired_state, status FROM system_deployments WHERE id = $1")
            .bind(deployment_id)
            .fetch_one(repository.pool())
            .await
            .unwrap();
    assert_eq!(desired_state, "stopped");
    assert_eq!(status, "stopping");

    // Runtime instances remain while cleanup is incomplete
    let count: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM runtime_instances WHERE deployment_id = $1")
            .bind(deployment_id)
            .fetch_one(repository.pool())
            .await
            .unwrap();
    assert_eq!(count, 1);

    // 2. Failed cleanup leaves status = stopping and records error
    let mock = MockActuator {
        fail_cleanup: AtomicBool::new(true),
        ..Default::default()
    };
    let report = repository
        .reconcile_runtime(&mock, Some(&world_id), Some(deployment_id))
        .await
        .unwrap();
    assert_eq!(report.deployments[0].status, "stopping");
    assert!(
        report.deployments[0]
            .last_error
            .as_ref()
            .unwrap()
            .contains("mock cleanup failed")
    );

    let (status, runtime_error): (String, Option<String>) =
        sqlx::query_as("SELECT status, runtime_error FROM system_deployments WHERE id = $1")
            .bind(deployment_id)
            .fetch_one(repository.pool())
            .await
            .unwrap();
    assert_eq!(status, "stopping");
    assert!(runtime_error.unwrap().contains("mock cleanup failed"));

    // 3. Later reconciliation retries and succeeds
    mock.fail_cleanup.store(false, Ordering::SeqCst);
    let report = repository
        .reconcile_runtime(&mock, Some(&world_id), Some(deployment_id))
        .await
        .unwrap();
    assert_eq!(report.deployments[0].status, "stopped");

    let (status, runtime_error): (String, Option<String>) =
        sqlx::query_as("SELECT status, runtime_error FROM system_deployments WHERE id = $1")
            .bind(deployment_id)
            .fetch_one(repository.pool())
            .await
            .unwrap();
    assert_eq!(status, "stopped");
    assert_eq!(runtime_error, None);

    // Runtime instances are gone after cleanup succeeds
    let count: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM runtime_instances WHERE deployment_id = $1")
            .bind(deployment_id)
            .fetch_one(repository.pool())
            .await
            .unwrap();
    assert_eq!(count, 0);

    // 4. Calling undeploy twice is harmless and idempotent
    let req2 = repository
        .request_undeploy_deployment(deployment_id)
        .await
        .unwrap();
    assert_eq!(req2.status, "stopped");
    assert_eq!(req2.deployments_requested, 0);
}

async fn insert_bare_deployment(
    pool: &sqlx::PgPool,
    digest: &str,
    world_id: &str,
    deployment_id: Uuid,
    revision: i64,
    desired_state: &str,
    activation_state: &str,
    status: &str,
) -> Result<sqlx::postgres::PgQueryResult, sqlx::Error> {
    sqlx::query(
        "INSERT INTO system_deployments \
         (id, manifest_digest, system_id, tenant_id, target_cohort, desired_state, activation_state, status, revision) \
         VALUES ($1, $2, $3, 'system', 'default', $4, $5, $6, $7)",
    )
    .bind(deployment_id)
    .bind(digest)
    .bind(world_id)
    .bind(desired_state)
    .bind(activation_state)
    .bind(status)
    .bind(revision)
    .execute(pool)
    .await
}

async fn insert_bare_manifest(pool: &sqlx::PgPool, digest: &str, world_id: &str) {
    sqlx::query(
        "INSERT INTO system_manifests (digest, source_digest, source_size, manifest_size, manifest) \
         VALUES ($1, 'src', 10, 10, '{}')",
    )
    .bind(digest)
    .execute(pool)
    .await
    .unwrap();

    sqlx::query(
        "INSERT INTO system_manifest_systems (manifest_digest, system_id, ordinal) VALUES ($1, $2, 0)",
    )
    .bind(digest)
    .bind(world_id)
    .execute(pool)
    .await
    .unwrap();
}

#[tokio::test]
#[ignore = "requires VALLED_TEST_DATABASE_URL"]
async fn one_active_deployment_per_world_enforced() {
    let url = std::env::var("VALLED_TEST_DATABASE_URL")
        .expect("VALLED_TEST_DATABASE_URL must be set for database tests");
    let repository = crate::cli::connect(&url).await.unwrap();

    let world_id = format!("test-active-unique-{}", Uuid::now_v7());
    let digest = format!("digest-{}", Uuid::now_v7());
    insert_bare_manifest(repository.pool(), &digest, &world_id).await;

    insert_bare_deployment(
        repository.pool(),
        &digest,
        &world_id,
        Uuid::now_v7(),
        1,
        "running",
        "active",
        "healthy",
    )
    .await
    .unwrap();

    let duplicate = insert_bare_deployment(
        repository.pool(),
        &digest,
        &world_id,
        Uuid::now_v7(),
        2,
        "running",
        "active",
        "healthy",
    )
    .await;
    assert!(
        duplicate.is_err(),
        "expected one_active_deployment_per_world to reject a second active row"
    );
}

#[tokio::test]
#[ignore = "requires VALLED_TEST_DATABASE_URL"]
async fn one_candidate_deployment_per_world_enforced() {
    let url = std::env::var("VALLED_TEST_DATABASE_URL")
        .expect("VALLED_TEST_DATABASE_URL must be set for database tests");
    let repository = crate::cli::connect(&url).await.unwrap();

    let world_id = format!("test-candidate-unique-{}", Uuid::now_v7());
    let digest = format!("digest-{}", Uuid::now_v7());
    insert_bare_manifest(repository.pool(), &digest, &world_id).await;

    // A candidate may coexist with an active revision for the same world...
    insert_bare_deployment(
        repository.pool(),
        &digest,
        &world_id,
        Uuid::now_v7(),
        1,
        "running",
        "active",
        "healthy",
    )
    .await
    .unwrap();
    insert_bare_deployment(
        repository.pool(),
        &digest,
        &world_id,
        Uuid::now_v7(),
        2,
        "running",
        "candidate",
        "planned",
    )
    .await
    .unwrap();

    // ...but a second candidate for the same world must not.
    let duplicate = insert_bare_deployment(
        repository.pool(),
        &digest,
        &world_id,
        Uuid::now_v7(),
        3,
        "running",
        "candidate",
        "planned",
    )
    .await;
    assert!(
        duplicate.is_err(),
        "expected one_candidate_deployment_per_world to reject a second candidate row"
    );
}

#[tokio::test]
#[ignore = "requires VALLED_TEST_DATABASE_URL"]
async fn desired_state_and_activation_state_must_stay_consistent() {
    let url = std::env::var("VALLED_TEST_DATABASE_URL")
        .expect("VALLED_TEST_DATABASE_URL must be set for database tests");
    let repository = crate::cli::connect(&url).await.unwrap();

    let world_id = format!("test-state-consistency-{}", Uuid::now_v7());
    let digest = format!("digest-{}", Uuid::now_v7());
    insert_bare_manifest(repository.pool(), &digest, &world_id).await;

    // desired_state = 'running' requires activation_state in
    // (candidate, active, draining) — 'inactive' must be rejected.
    let inconsistent_running = insert_bare_deployment(
        repository.pool(),
        &digest,
        &world_id,
        Uuid::now_v7(),
        1,
        "running",
        "inactive",
        "planned",
    )
    .await;
    assert!(inconsistent_running.is_err());

    // desired_state = 'stopped' requires activation_state = 'inactive'.
    let inconsistent_stopped = insert_bare_deployment(
        repository.pool(),
        &digest,
        &world_id,
        Uuid::now_v7(),
        2,
        "stopped",
        "active",
        "stopped",
    )
    .await;
    assert!(inconsistent_stopped.is_err());
}
