use std::{
    collections::HashSet,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
};

use clap::Parser as _;
use uuid::Uuid;

use crate::{
    cli::{Cli, Command},
    data::pgsql::pgpieces::runtime::{
        ReconcileReport, ReconciledDeployment, ReconciledRunner, UndeployReport,
    },
    deploy::runtime::{
        RunnerHealth, RunnerInstance, RunnerObservation, RunnerObservationStatus, RunnerOutcome,
        RunnerTarget, RuntimeActuator, RuntimeCleanup,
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

/// A runtime that records what it was asked to converge onto, without any
/// cluster behind it.
#[derive(Default)]
struct MockActuator {
    healthy: AtomicBool,
    apply_calls: AtomicUsize,
    /// Every `(runner id, desired replicas)` pair convergence was asked for.
    converged: Arc<Mutex<Vec<(String, u32)>>>,
    fail_cleanup: AtomicBool,
    /// Defaults to `false` (not yet drained) — a mock actuator should never
    /// silently report a deployment drained unless a test says so.
    drained: AtomicBool,
    cleaned_up: Arc<Mutex<Vec<Uuid>>>,
    orphans_removed: Arc<Mutex<Vec<String>>>,
}

impl MockActuator {
    fn instance_name(&self, deployment_id: Uuid, runner_id: &str, replica: u32) -> String {
        format!("valle-{}-{runner_id}-{replica}", deployment_id.simple())
    }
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
            .map(|runner| RunnerOutcome {
                runner_id: runner.plan.tram_id.clone(),
                health: if self.healthy.load(Ordering::SeqCst) {
                    RunnerHealth::Healthy
                } else {
                    RunnerHealth::failed("mock apply failed")
                },
                instances: (0..runner.replicas.baseline)
                    .map(|replica| RunnerInstance {
                        replica,
                        instance_id: format!("mock-id-{}-{replica}", runner.plan.tram_id),
                        instance_name: self.instance_name(
                            deployment.deployment_id,
                            &runner.plan.tram_id,
                            replica,
                        ),
                    })
                    .collect(),
            })
            .collect())
    }

    async fn converge(
        &self,
        deployment: &DeploymentPlan,
        targets: &[RunnerTarget],
    ) -> anyhow::Result<Vec<RunnerObservation>> {
        let healthy = self.healthy.load(Ordering::SeqCst);
        let mut observations = Vec::new();
        for target in targets {
            self.converged
                .lock()
                .unwrap()
                .push((target.runner_id.clone(), target.desired_replicas));
            observations.push(RunnerObservation {
                runner_id: target.runner_id.clone(),
                desired_replicas: target.desired_replicas,
                ready_replicas: if healthy { target.desired_replicas } else { 0 },
                status: if healthy {
                    RunnerObservationStatus::Healthy
                } else {
                    RunnerObservationStatus::failed(format!(
                        "Deployment `{}` does not exist",
                        self.instance_name(deployment.deployment_id, &target.runner_id, 0)
                    ))
                },
                instances: if healthy {
                    (0..target.desired_replicas)
                        .map(|replica| RunnerInstance {
                            replica,
                            instance_id: format!("mock-id-{}-{replica}", target.runner_id),
                            instance_name: self.instance_name(
                                deployment.deployment_id,
                                &target.runner_id,
                                replica,
                            ),
                        })
                        .collect()
                } else {
                    Vec::new()
                },
            });
        }
        Ok(observations)
    }

    async fn cleanup(&self, deployment: &DeploymentPlan) -> anyhow::Result<RuntimeCleanup> {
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
            .flat_map(|runner| {
                (0..runner.replicas.baseline).map(|replica| {
                    self.instance_name(deployment.deployment_id, &runner.plan.tram_id, replica)
                })
            })
            .collect::<Vec<_>>();
        let consumers = deployment
            .runners
            .iter()
            .filter_map(|runner| match &runner.plan.transport.input {
                valle_core::plans::InputTransport::Nats { consumer, .. } => Some(consumer.clone()),
                _ => None,
            })
            .collect();
        Ok(RuntimeCleanup {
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

    async fn sweep_orphans(
        &self,
        _active_deployments: &HashSet<Uuid>,
    ) -> anyhow::Result<Vec<String>> {
        let removed = self.orphans_removed.lock().unwrap().clone();
        Ok(removed)
    }
}
/// Stages one world with a real immutable plan so reconciliation has
/// something to converge against, and records `desired_replicas` as the live
/// target in PostgreSQL.
async fn insert_planned_deployment(
    repository: &crate::data::pgsql::postgres::PostgresRepository,
    world_id: &str,
    desired_replicas: i32,
) -> DeploymentPlan {
    let source = format!(
        r#"
component raw {{
  version: 1.0.0
  schema: "valle:raw@1"
}}
component processed {{
  version: 1.0.0
  schema: "valle:processed@1"
}}
system worker {{
  version: 1.0.0
  uses: valle:raw@1.0.0
  match: {{ all: [raw] }}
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
    let mut deployment = crate::deploy::planner::compile(
        &digest,
        &manifest,
        &crate::proto::deploy::DeploymentConfig {
            worker_image: "valle/vworker:test".into(),
            plan_bucket: "valle-plans".into(),
            minio_endpoint: "http://unused".into(),
            minio_region: "us-east-1".into(),
            minio_access_key: "development".into(),
            minio_secret_key: "development".into(),
            minio_allow_http: true,
        },
    )
    .unwrap()
    .remove(0);
    // Baseline stays 1; widen upward elasticity so a live target above the
    // plan's starting capacity still falls inside the policy band.
    deployment.runners[0].replicas.elasticity.up = desired_replicas.max(1) as u32;
    let runner = &deployment.runners[0];

    sqlx::query(
        "INSERT INTO system_deployments \
         (id, manifest_digest, system_id, tenant_id, deployment_plan, revision, \
          target_cohort, desired_state, activation_state, status) \
         VALUES ($1, $2, $3, 'system', $4, 1, 'default', 'running', 'active', 'healthy')",
    )
    .bind(deployment.deployment_id)
    .bind(&digest)
    .bind(world_id)
    .bind(sqlx::types::Json(&deployment))
    .execute(repository.pool())
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO deployment_workers \
         (deployment_id, manifest_digest, worker_id, worker_kind, minimum_replicas, \
          baseline_replicas, maximum_replicas, desired_replicas, plan_digest, status) \
         VALUES ($1, $2, $3, 'runner', 0, 1, 8, $4, $5, 'healthy')",
    )
    .bind(deployment.deployment_id)
    .bind(&digest)
    .bind(&runner.plan.tram_id)
    .bind(desired_replicas)
    .bind(runner.object.digest().hex())
    .execute(repository.pool())
    .await
    .unwrap();

    deployment
}

#[tokio::test]
#[ignore = "requires VALLED_TEST_DATABASE_URL"]
async fn reconcile_records_runner_observations_and_then_undeploys() {
    let url = std::env::var("VALLED_TEST_DATABASE_URL")
        .expect("VALLED_TEST_DATABASE_URL must be set for database tests");
    let repository = crate::cli::connect(&url).await.unwrap();

    let world_id = format!("test-world-{}", Uuid::now_v7());
    let deployment = insert_planned_deployment(&repository, &world_id, 1).await;
    let deployment_id = deployment.deployment_id;
    let runner_id = deployment.runners[0].plan.tram_id.clone();

    // 1. The workload is gone: the observation is failed, and the stale
    //    instance snapshot must not survive it.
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

    let (worker_status, last_error): (String, Option<String>) = sqlx::query_as(
        "SELECT status, last_error FROM deployment_workers WHERE deployment_id = $1 AND worker_id = $2",
    )
    .bind(deployment_id)
    .bind(&runner_id)
    .fetch_one(repository.pool())
    .await
    .unwrap();
    assert_eq!(worker_status, "failed");
    assert!(last_error.unwrap().contains("does not exist"));

    let dep_status: String =
        sqlx::query_scalar("SELECT status FROM system_deployments WHERE id = $1")
            .bind(deployment_id)
            .fetch_one(repository.pool())
            .await
            .unwrap();
    assert_eq!(dep_status, "failed");

    let instance_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM runtime_instances WHERE deployment_id = $1 AND worker_id = $2",
    )
    .bind(deployment_id)
    .bind(&runner_id)
    .fetch_one(repository.pool())
    .await
    .unwrap();
    assert_eq!(instance_count, 0);

    // 2. The controller converged: the observed pods become the recorded
    //    instance snapshot.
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
    .bind(&runner_id)
    .fetch_one(repository.pool())
    .await
    .unwrap();
    assert_eq!(instance_count, 1);

    // 3. Request undeploy and let reconciliation perform runtime cleanup.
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
    .bind(&runner_id)
    .fetch_one(repository.pool())
    .await
    .unwrap();
    assert_eq!(worker_status, "stopped");

    let instance_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM runtime_instances WHERE deployment_id = $1 AND worker_id = $2",
    )
    .bind(deployment_id)
    .bind(&runner_id)
    .fetch_one(repository.pool())
    .await
    .unwrap();
    assert_eq!(instance_count, 0);

    // 4. Subsequent reconciliation skips the stopped deployment.
    let after_undeploy = repository
        .reconcile_runtime(&mock, Some(&world_id), Some(deployment_id))
        .await
        .unwrap();
    assert_eq!(after_undeploy.reconciled_deployments, 0);
}

#[tokio::test]
#[ignore = "requires VALLED_TEST_DATABASE_URL"]
async fn reconciliation_converges_runners_onto_their_live_replica_target() {
    let url = std::env::var("VALLED_TEST_DATABASE_URL")
        .expect("VALLED_TEST_DATABASE_URL must be set for database tests");
    let repository = crate::cli::connect(&url).await.unwrap();
    let world_id = format!("test-converge-{}", Uuid::now_v7());

    // The plan's baseline is 1; PostgreSQL holds the live target of 2.
    let deployment = insert_planned_deployment(&repository, &world_id, 2).await;
    let deployment_id = deployment.deployment_id;
    let runner_id = deployment.runners[0].plan.tram_id.clone();

    let mock = MockActuator {
        healthy: AtomicBool::new(true),
        ..Default::default()
    };
    let report = repository
        .reconcile_runtime(&mock, Some(&world_id), Some(deployment_id))
        .await
        .unwrap();

    // Reconciliation restores controller desired state; it never reapplies
    // the whole deployment, which would restart healthy siblings.
    assert_eq!(mock.apply_calls.load(Ordering::SeqCst), 0);
    assert_eq!(
        mock.converged.lock().unwrap().as_slice(),
        &[(runner_id, 2)],
        "convergence must use the live PostgreSQL target, not the plan baseline"
    );
    assert_eq!(report.healthy_instances, 2);
    assert_eq!(report.failed_instances, 0);
    assert_eq!(report.deployments[0].status, "healthy");
    assert_eq!(report.deployments[0].runners[0].healthy_replicas, 2);

    // The whole observed pod set becomes the recorded snapshot.
    let instance_count: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM runtime_instances WHERE deployment_id = $1")
            .bind(deployment_id)
            .fetch_one(repository.pool())
            .await
            .unwrap();
    assert_eq!(instance_count, 2);
}

#[tokio::test]
#[ignore = "requires VALLED_TEST_DATABASE_URL"]
async fn undeploy_phased_lifecycle_and_failure_retry() {
    let url = std::env::var("VALLED_TEST_DATABASE_URL")
        .expect("VALLED_TEST_DATABASE_URL must be set for database tests");
    let repository = crate::cli::connect(&url).await.unwrap();

    let world_id = format!("test-phased-{}", Uuid::now_v7());
    // Runtime cleanup needs a real pinned plan; a bare deployment must fail
    // closed before the actuator is called.
    let deployment = insert_planned_deployment(&repository, &world_id, 1).await;
    let deployment_id = deployment.deployment_id;
    sqlx::query(
        "INSERT INTO runtime_instances (deployment_id, worker_id, replica, runtime_kind, instance_id, instance_name) \
         VALUES ($1, 'worker', 0, 'mock', 'i1', 'valle-inst-0')",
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

    // A late runtime status write cannot turn stop intent back into a failure.
    assert!(repository.record_deployment_runtime_status(deployment_id, "failed").await.is_err());
    let status: String = sqlx::query_scalar("SELECT status FROM system_deployments WHERE id = $1")
        .bind(deployment_id)
        .fetch_one(repository.pool())
        .await
        .unwrap();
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

#[tokio::test]
#[ignore = "requires VALLED_TEST_DATABASE_URL"]
async fn aborted_candidate_cleanup_is_retried_and_completed_failures_do_not_block_running_worlds() {
    let url = std::env::var("VALLED_TEST_DATABASE_URL").unwrap();
    let repository = crate::cli::connect(&url).await.unwrap();
    let failed = insert_planned_deployment(
        &repository,
        &format!("failed-history-{}", Uuid::now_v7()),
        1,
    )
    .await;
    sqlx::query("UPDATE system_deployments SET desired_state='stopped', activation_state='inactive', status='failed', runtime_error='activation failed' WHERE id=$1")
        .bind(failed.deployment_id).execute(repository.pool()).await.unwrap();
    let mock = MockActuator {
        fail_cleanup: AtomicBool::new(true),
        healthy: AtomicBool::new(true),
        ..Default::default()
    };
    let report = repository
        .reconcile_runtime(&mock, None, Some(failed.deployment_id))
        .await
        .unwrap();
    assert_eq!(report.deployments[0].status, "failed");
    let stopped: Option<chrono::DateTime<chrono::Utc>> =
        sqlx::query_scalar("SELECT stopped_at FROM system_deployments WHERE id=$1")
            .bind(failed.deployment_id)
            .fetch_one(repository.pool())
            .await
            .unwrap();
    assert!(stopped.is_none());
    mock.fail_cleanup.store(false, Ordering::SeqCst);
    let report = repository
        .reconcile_runtime(&mock, None, Some(failed.deployment_id))
        .await
        .unwrap();
    assert_eq!(report.deployments[0].status, "failed");
    let (status, stopped): (String, Option<chrono::DateTime<chrono::Utc>>) =
        sqlx::query_as("SELECT status, stopped_at FROM system_deployments WHERE id=$1")
            .bind(failed.deployment_id)
            .fetch_one(repository.pool())
            .await
            .unwrap();
    assert_eq!(status, "failed");
    assert!(stopped.is_some());
    let running = insert_planned_deployment(
        &repository,
        &format!("live-after-failure-{}", Uuid::now_v7()),
        1,
    )
    .await;
    let report = repository
        .reconcile_runtime(&mock, None, None)
        .await
        .unwrap();
    assert!(
        report
            .deployments
            .iter()
            .any(|d| d.deployment_id == running.deployment_id)
    );
    assert!(
        !report
            .deployments
            .iter()
            .any(|d| d.deployment_id == failed.deployment_id)
    );
}
