//! Database-backed tests for staged deployment activation: candidates,
//! promotion, abort, and draining. Requires `VALLED_TEST_DATABASE_URL`.

use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use async_trait::async_trait;
use uuid::Uuid;
use valang::{CompileOptions, LanguageProfile, ValangManifest};
use valle_core::services::NativeServiceDescriptor;

use crate::{
    data::pgsql::postgres::PostgresRepository,
    deploy::{
        planner,
        runtime::{
            DrainStatus, RunnerHealth, RunnerObservation, RunnerObservationStatus, RunnerOutcome,
            RunnerTarget, RuntimeActuator, RuntimeCleanup,
        },
    },
    proto::{
        deploy::{DeploymentConfig, DeploymentPlan},
        domain::ValangSubmission,
    },
};

fn deployment_config() -> DeploymentConfig {
    DeploymentConfig {
        worker_image: "registry.local/vworker:dev".into(),
        plan_bucket: "valle-plans".into(),
        minio_endpoint: "http://unused".into(),
        minio_region: "us-east-1".into(),
        minio_access_key: "development".into(),
        minio_secret_key: "development".into(),
        minio_allow_http: true,
    }
}

fn one_world_source(world_id: &str) -> String {
    format!(
        r#"
system worker {{
  version: 1.0.0
  uses: valle:worker@1.0.0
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
    )
}

fn two_world_source(first: &str, second: &str) -> String {
    format!(
        r#"
system worker {{
  version: 1.0.0
  uses: valle:worker@1.0.0
  match: {{ all: [raw] }}
  reads: [raw]
  writes: [processed]
  run-on: worker
}}
world {first} {{ version: 1.0.0
  systems: [worker@1.0.0] }}
world {second} {{ version: 1.0.0
  systems: [worker@1.0.0] }}
"#
    )
}

async fn compile_and_stage(
    repository: &PostgresRepository,
    source: &str,
) -> anyhow::Result<(
    ValangSubmission,
    String,
    ValangManifest,
    Vec<DeploymentPlan>,
)> {
    compile_and_stage_with_services(repository, source, &[]).await
}

/// Stages exactly what the daemon would after `Deployer::deploy`: compiled
/// runners with their native services resolved and attached.
pub(super) async fn compile_and_stage_with_services(
    repository: &PostgresRepository,
    source: &str,
    native_services: &[NativeServiceDescriptor],
) -> anyhow::Result<(
    ValangSubmission,
    String,
    ValangManifest,
    Vec<DeploymentPlan>,
)> {
    let manifest = valang::compile(source, CompileOptions::system(LanguageProfile::Valle))?;
    let digest = repository.component_manifest(source, &manifest).await?;
    let mut deployments = planner::compile(&digest, &manifest, &deployment_config())?;
    if !native_services.is_empty() {
        planner::attach_native_services(&manifest, &mut deployments, native_services)?;
    }

    let submission = ValangSubmission {
        id: Uuid::now_v7(),
        source: source.to_owned(),
        source_digest: blake3::hash(source.as_bytes()).to_hex().to_string(),
        profile: "valle".into(),
        author_plane: "system".into(),
        tenant_id: Some("system".into()),
        submitted_by: "staged-activation-test".into(),
    };

    // Submissions are claimed (status = 'compiling') before staging is
    // allowed to mark them 'deploying' — mirror that lifecycle rather than
    // inserting straight into 'pending'.
    sqlx::query(
        "INSERT INTO virlang_submissions \
         (id, source, source_digest, profile, author_plane, tenant_id, submitted_by, \
          idempotency_key, status) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $1::text, 'compiling')",
    )
    .bind(submission.id)
    .bind(&submission.source)
    .bind(&submission.source_digest)
    .bind(&submission.profile)
    .bind(&submission.author_plane)
    .bind(&submission.tenant_id)
    .bind(&submission.submitted_by)
    .execute(repository.pool())
    .await?;

    let claimed_until = chrono::Utc::now() + chrono::Duration::minutes(5);
    repository
        .stage_manifest_deployments(&submission, &digest, &manifest, &deployments, claimed_until)
        .await?;

    Ok((submission, digest, manifest, deployments))
}

/// Marks every deployment healthy the same way the daemon's
/// `actuate_and_verify` would after a successful `apply()`, without needing
/// a real actuator: writes `deployment_workers.status` and the aggregate
/// `system_deployments.status`.
pub(super) async fn mark_healthy(
    repository: &PostgresRepository,
    actuator: &dyn RuntimeActuator,
    deployment: &DeploymentPlan,
) -> anyhow::Result<()> {
    let outcomes = actuator.apply(deployment).await?;
    for outcome in &outcomes {
        repository
            .record_runner_outcome(deployment.deployment_id, actuator.kind(), outcome)
            .await?;
    }
    repository
        .record_deployment_runtime_status(deployment.deployment_id, "healthy")
        .await?;
    Ok(())
}

pub(super) async fn activation_state(
    repository: &PostgresRepository,
    deployment_id: Uuid,
) -> String {
    sqlx::query_scalar("SELECT activation_state FROM system_deployments WHERE id = $1")
        .bind(deployment_id)
        .fetch_one(repository.pool())
        .await
        .unwrap()
}

async fn desired_and_status(
    repository: &PostgresRepository,
    deployment_id: Uuid,
) -> (String, String) {
    sqlx::query_as("SELECT desired_state, status FROM system_deployments WHERE id = $1")
        .bind(deployment_id)
        .fetch_one(repository.pool())
        .await
        .unwrap()
}

#[derive(Default)]
pub(super) struct TestActuator {
    healthy: AtomicBool,
    drained: AtomicBool,
    cleaned_up: std::sync::Mutex<Vec<Uuid>>,
}

impl TestActuator {
    pub(super) fn healthy() -> Self {
        Self {
            healthy: AtomicBool::new(true),
            ..Default::default()
        }
    }
}

#[async_trait]
impl RuntimeActuator for TestActuator {
    fn kind(&self) -> &'static str {
        "test"
    }

    async fn ensure_topology(&self, _deployment: &DeploymentPlan) -> anyhow::Result<()> {
        Ok(())
    }

    async fn apply(&self, deployment: &DeploymentPlan) -> anyhow::Result<Vec<RunnerOutcome>> {
        Ok(deployment
            .runners
            .iter()
            .map(|runner| RunnerOutcome {
                runner_id: runner.plan.tram_id.clone(),
                health: if self.healthy.load(Ordering::SeqCst) {
                    RunnerHealth::Healthy
                } else {
                    RunnerHealth::failed("test actuator configured unhealthy")
                },
                instances: Vec::new(),
            })
            .collect())
    }

    async fn cleanup(&self, deployment: &DeploymentPlan) -> anyhow::Result<RuntimeCleanup> {
        self.cleaned_up
            .lock()
            .unwrap()
            .push(deployment.deployment_id);
        Ok(RuntimeCleanup::default())
    }

    async fn drain_status(&self, _deployment: &DeploymentPlan) -> anyhow::Result<DrainStatus> {
        Ok(DrainStatus {
            drained: self.drained.load(Ordering::SeqCst),
            runners: Vec::new(),
        })
    }

    async fn converge(
        &self,
        _deployment: &DeploymentPlan,
        targets: &[RunnerTarget],
    ) -> anyhow::Result<Vec<RunnerObservation>> {
        Ok(targets
            .iter()
            .map(|target| RunnerObservation {
                runner_id: target.runner_id.clone(),
                desired_replicas: target.desired_replicas,
                ready_replicas: if self.healthy.load(Ordering::SeqCst) {
                    target.desired_replicas
                } else {
                    0
                },
                status: if self.healthy.load(Ordering::SeqCst) {
                    RunnerObservationStatus::Healthy
                } else {
                    RunnerObservationStatus::failed("test actuator configured unhealthy")
                },
                instances: Vec::new(),
            })
            .collect())
    }

    async fn sweep_orphans(
        &self,
        _active_deployments: &std::collections::HashSet<Uuid>,
    ) -> anyhow::Result<Vec<String>> {
        Ok(Vec::new())
    }
}

pub(super) fn connect_url() -> String {
    std::env::var("VALLED_TEST_DATABASE_URL")
        .expect("VALLED_TEST_DATABASE_URL must be set for database tests")
}

#[tokio::test]
#[ignore = "requires VALLED_TEST_DATABASE_URL"]
async fn active_and_candidate_may_coexist() {
    let repository = crate::cli::connect(&connect_url()).await.unwrap();
    let world_id = format!("test-coexist-{}", Uuid::now_v7());

    let (_submission, _digest, _manifest, deployments) =
        compile_and_stage(&repository, &one_world_source(&world_id))
            .await
            .unwrap();
    let candidate = &deployments[0];

    // A staged candidate does not conflict with itself being the only row;
    // promote it so a second submission can stage a genuine candidate
    // alongside an active revision.
    let actuator = TestActuator::healthy();
    mark_healthy(&repository, &actuator, candidate)
        .await
        .unwrap();
    repository
        .promote_manifest_deployments(_submission.id, &_digest, &deployments)
        .await
        .unwrap();
    assert_eq!(
        activation_state(&repository, candidate.deployment_id).await,
        "active"
    );

    let (submission2, digest2, _manifest2, deployments2) =
        compile_and_stage(&repository, &one_world_source(&world_id))
            .await
            .unwrap();
    let second_candidate = &deployments2[0];
    assert_eq!(
        activation_state(&repository, second_candidate.deployment_id).await,
        "candidate"
    );
    // The first revision is still active while the second stages.
    assert_eq!(
        activation_state(&repository, candidate.deployment_id).await,
        "active"
    );

    let _ = (submission2, digest2);
}

#[tokio::test]
#[ignore = "requires VALLED_TEST_DATABASE_URL"]
async fn second_candidate_for_the_same_world_is_rejected() {
    let repository = crate::cli::connect(&connect_url()).await.unwrap();
    let world_id = format!("test-candidate-unique-{}", Uuid::now_v7());
    let source = one_world_source(&world_id);

    let (_submission1, _digest1, _manifest1, deployments1) =
        compile_and_stage(&repository, &source).await.unwrap();

    // A second stage attempt against the same world, while the first
    // candidate is still pending, must violate the partial unique index
    // (a fresh planner::compile call produces a distinct deployment_id, so
    // this is a genuine second candidate row, not a primary-key collision).
    let result = compile_and_stage(&repository, &source).await;
    assert!(
        result.is_err(),
        "expected the second candidate insert to fail against one_candidate_deployment_per_world"
    );

    let _ = deployments1;
}

#[tokio::test]
#[ignore = "requires VALLED_TEST_DATABASE_URL"]
async fn staging_does_not_touch_active_system_plans() {
    let repository = crate::cli::connect(&connect_url()).await.unwrap();
    let world_id = format!("test-stage-plans-{}", Uuid::now_v7());

    let (_submission, _digest, _manifest, deployments) =
        compile_and_stage(&repository, &one_world_source(&world_id))
            .await
            .unwrap();

    let plan_count: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM active_ecs_system_plans WHERE world_id = $1")
            .bind(&world_id)
            .fetch_one(repository.pool())
            .await
            .unwrap();
    assert_eq!(plan_count, 0, "staging must not activate system plans");

    let _ = deployments;
}

#[tokio::test]
#[ignore = "requires VALLED_TEST_DATABASE_URL"]
async fn healthy_candidate_promotion_switches_plans_atomically_and_drains_the_old_active() {
    let repository = crate::cli::connect(&connect_url()).await.unwrap();
    let world_id = format!("test-promote-{}", Uuid::now_v7());
    let actuator = TestActuator::healthy();

    // First revision: stage, mark healthy, promote.
    let (submission1, digest1, _manifest1, deployments1) =
        compile_and_stage(&repository, &one_world_source(&world_id))
            .await
            .unwrap();
    let first = &deployments1[0];
    mark_healthy(&repository, &actuator, first).await.unwrap();
    repository
        .promote_manifest_deployments(submission1.id, &digest1, &deployments1)
        .await
        .unwrap();
    assert_eq!(
        activation_state(&repository, first.deployment_id).await,
        "active"
    );

    let plan_owner: Uuid =
        sqlx::query_scalar("SELECT deployment_id FROM active_ecs_system_plans WHERE world_id = $1")
            .bind(&world_id)
            .fetch_one(repository.pool())
            .await
            .unwrap();
    assert_eq!(plan_owner, first.deployment_id);

    // Second revision: stage, mark healthy, promote. The first must drain.
    let (submission2, digest2, _manifest2, deployments2) =
        compile_and_stage(&repository, &one_world_source(&world_id))
            .await
            .unwrap();
    let second = &deployments2[0];
    mark_healthy(&repository, &actuator, second).await.unwrap();
    repository
        .promote_manifest_deployments(submission2.id, &digest2, &deployments2)
        .await
        .unwrap();

    assert_eq!(
        activation_state(&repository, second.deployment_id).await,
        "active"
    );
    assert_eq!(
        activation_state(&repository, first.deployment_id).await,
        "draining"
    );
    // A draining revision keeps serving: desired_state stays running.
    let (desired_state, _status) = desired_and_status(&repository, first.deployment_id).await;
    assert_eq!(desired_state, "running");

    let plan_owner: Uuid =
        sqlx::query_scalar("SELECT deployment_id FROM active_ecs_system_plans WHERE world_id = $1")
            .bind(&world_id)
            .fetch_one(repository.pool())
            .await
            .unwrap();
    assert_eq!(
        plan_owner, second.deployment_id,
        "active_ecs_system_plans must point at the newly promoted revision"
    );

    // Only one row can carry a given world's routing authority.
    let plan_rows: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM active_ecs_system_plans WHERE world_id = $1")
            .bind(&world_id)
            .fetch_one(repository.pool())
            .await
            .unwrap();
    assert_eq!(plan_rows, 1);
}

#[tokio::test]
#[ignore = "requires VALLED_TEST_DATABASE_URL"]
async fn candidate_failure_leaves_the_active_revision_untouched() {
    let repository = crate::cli::connect(&connect_url()).await.unwrap();
    let world_id = format!("test-abort-{}", Uuid::now_v7());
    let healthy_actuator = TestActuator::healthy();

    // Promote a first, healthy revision.
    let (submission1, digest1, _manifest1, deployments1) =
        compile_and_stage(&repository, &one_world_source(&world_id))
            .await
            .unwrap();
    let active = &deployments1[0];
    mark_healthy(&repository, &healthy_actuator, active)
        .await
        .unwrap();
    repository
        .promote_manifest_deployments(submission1.id, &digest1, &deployments1)
        .await
        .unwrap();

    // Stage a second revision and abort it instead of promoting.
    let (submission2, digest2, manifest2, deployments2) =
        compile_and_stage(&repository, &one_world_source(&world_id))
            .await
            .unwrap();
    let candidate = &deployments2[0];

    let failing_actuator = TestActuator::default(); // healthy: false, but cleanup still succeeds
    repository
        .abort_manifest_deployments(
            submission2.id,
            &digest2,
            Some(&failing_actuator),
            &deployments2,
            "candidate did not become healthy",
        )
        .await
        .unwrap();

    // The active revision never moved.
    assert_eq!(
        activation_state(&repository, active.deployment_id).await,
        "active"
    );
    let (desired_state, status) = desired_and_status(&repository, active.deployment_id).await;
    assert_eq!(desired_state, "running");
    assert_eq!(status, "healthy");

    // The candidate is now a permanent, inactive, failed record.
    assert_eq!(
        activation_state(&repository, candidate.deployment_id).await,
        "inactive"
    );
    let (desired_state, status) = desired_and_status(&repository, candidate.deployment_id).await;
    assert_eq!(desired_state, "stopped");
    assert_eq!(status, "failed");

    // Cleanup touched only the aborted candidate, never the active revision.
    assert_eq!(
        failing_actuator.cleaned_up.lock().unwrap().as_slice(),
        &[candidate.deployment_id]
    );

    // A new candidate may now be staged for this world again.
    let (_submission3, _digest3, _manifest3, deployments3) =
        compile_and_stage(&repository, &one_world_source(&world_id))
            .await
            .unwrap();
    assert_eq!(
        activation_state(&repository, deployments3[0].deployment_id).await,
        "candidate"
    );

    let _ = manifest2;
}

#[tokio::test]
#[ignore = "requires VALLED_TEST_DATABASE_URL"]
async fn multi_world_promotion_is_all_or_nothing() {
    let repository = crate::cli::connect(&connect_url()).await.unwrap();
    let world_a = format!("test-multi-a-{}", Uuid::now_v7());
    let world_b = format!("test-multi-b-{}", Uuid::now_v7());
    let source = two_world_source(&world_a, &world_b);

    let (submission, digest, _manifest, deployments) =
        compile_and_stage(&repository, &source).await.unwrap();
    assert_eq!(deployments.len(), 2);

    // Only mark the first world's candidate healthy; leave the second
    // `planned` so promotion's health guard rejects it.
    let a = deployments
        .iter()
        .find(|deployment| deployment.world_id == world_a)
        .unwrap();
    let b = deployments
        .iter()
        .find(|deployment| deployment.world_id == world_b)
        .unwrap();
    repository
        .record_deployment_runtime_status(a.deployment_id, "healthy")
        .await
        .unwrap();

    let result = repository
        .promote_manifest_deployments(submission.id, &digest, &deployments)
        .await;
    assert!(
        result.is_err(),
        "promotion must fail as a whole when any world's candidate is not healthy"
    );

    // Neither candidate was promoted: the transaction rolled back.
    assert_eq!(
        activation_state(&repository, a.deployment_id).await,
        "candidate"
    );
    assert_eq!(
        activation_state(&repository, b.deployment_id).await,
        "candidate"
    );
}

#[tokio::test]
#[ignore = "requires VALLED_TEST_DATABASE_URL"]
async fn draining_deployment_stays_alive_while_messages_are_pending() {
    let repository = crate::cli::connect(&connect_url()).await.unwrap();
    let world_id = format!("test-drain-{}", Uuid::now_v7());
    let actuator = Arc::new(TestActuator::healthy());

    // Promote a first revision, then promote a second so the first drains.
    let (submission1, digest1, _manifest1, deployments1) =
        compile_and_stage(&repository, &one_world_source(&world_id))
            .await
            .unwrap();
    let first = &deployments1[0];
    mark_healthy(&repository, actuator.as_ref(), first)
        .await
        .unwrap();
    repository
        .promote_manifest_deployments(submission1.id, &digest1, &deployments1)
        .await
        .unwrap();

    let (submission2, digest2, _manifest2, deployments2) =
        compile_and_stage(&repository, &one_world_source(&world_id))
            .await
            .unwrap();
    let second = &deployments2[0];
    mark_healthy(&repository, actuator.as_ref(), second)
        .await
        .unwrap();
    repository
        .promote_manifest_deployments(submission2.id, &digest2, &deployments2)
        .await
        .unwrap();
    assert_eq!(
        activation_state(&repository, first.deployment_id).await,
        "draining"
    );

    // Messages still pending: draining must not advance.
    actuator.drained.store(false, Ordering::SeqCst);
    let reports = repository
        .drain_deployments(actuator.as_ref())
        .await
        .unwrap();
    assert!(reports.is_empty(), "nothing should finish draining yet");
    assert_eq!(
        activation_state(&repository, first.deployment_id).await,
        "draining"
    );
    let (desired_state, _status) = desired_and_status(&repository, first.deployment_id).await;
    assert_eq!(desired_state, "running", "draining revision keeps serving");

    // Once drained, it is cleaned up and finalized like an ordinary undeploy.
    actuator.drained.store(true, Ordering::SeqCst);
    let reports = repository
        .drain_deployments(actuator.as_ref())
        .await
        .unwrap();
    assert_eq!(reports.len(), 1);
    assert_eq!(
        activation_state(&repository, first.deployment_id).await,
        "inactive"
    );
    let (desired_state, status) = desired_and_status(&repository, first.deployment_id).await;
    assert_eq!(desired_state, "stopped");
    assert_eq!(status, "stopped");
    assert!(
        actuator
            .cleaned_up
            .lock()
            .unwrap()
            .contains(&first.deployment_id)
    );
    // The still-active second revision was never touched by draining.
    assert_eq!(
        activation_state(&repository, second.deployment_id).await,
        "active"
    );
}

fn elastic_world_source(world_id: &str) -> String {
    format!(
        r#"
system worker {{
  version: 1.0.0
  uses: valle:worker@1.0.0
  match: {{ all: [raw] }}
  reads: [raw]
  writes: [processed]
  run-on: worker
  runtime: {{
      replicas: {{
          baseline: 3
          elasticity: {{ down: 1, up: 2 }}
      }}
  }}
}}
world {world_id} {{
  version: 1.0.0
  systems: [worker@1.0.0]
}}
"#
    )
}

#[tokio::test]
#[ignore = "requires VALLED_TEST_DATABASE_URL"]
async fn staging_derives_and_stores_correct_replica_bounds() {
    let repository = crate::cli::connect(&connect_url()).await.unwrap();
    let world_id = format!("test-bounds-{}", Uuid::now_v7());

    let (_submission, _digest, _manifest, deployments) =
        compile_and_stage(&repository, &elastic_world_source(&world_id))
            .await
            .unwrap();
    let deployment_id = deployments[0].deployment_id;

    let (minimum, baseline, maximum, desired): (i32, i32, i32, i32) = sqlx::query_as(
        "SELECT minimum_replicas, baseline_replicas, maximum_replicas, desired_replicas \
         FROM deployment_workers WHERE deployment_id = $1",
    )
    .bind(deployment_id)
    .fetch_one(repository.pool())
    .await
    .unwrap();

    assert_eq!(minimum, 2, "baseline 3 - down 1");
    assert_eq!(baseline, 3);
    assert_eq!(maximum, 5, "baseline 3 + up 2");
    // A candidate always starts at the baseline, never the minimum.
    assert_eq!(desired, 3);
}

#[tokio::test]
#[ignore = "requires VALLED_TEST_DATABASE_URL"]
async fn desired_replicas_outside_the_band_is_rejected() {
    let repository = crate::cli::connect(&connect_url()).await.unwrap();
    let world_id = format!("test-band-reject-{}", Uuid::now_v7());

    let (_submission, _digest, _manifest, deployments) =
        compile_and_stage(&repository, &elastic_world_source(&world_id))
            .await
            .unwrap();
    let deployment_id = deployments[0].deployment_id;

    // Band is [2, 5] (baseline 3, down 1, up 2) — 6 is above the maximum
    // and must be rejected by the `deployment_workers_desired_within_bounds`
    // constraint, not silently accepted.
    let result =
        sqlx::query("UPDATE deployment_workers SET desired_replicas = 6 WHERE deployment_id = $1")
            .bind(deployment_id)
            .execute(repository.pool())
            .await;

    let error = result.expect_err("desired replicas above the policy maximum must be rejected");
    assert!(
        error
            .to_string()
            .contains("deployment_workers_desired_within_bounds"),
        "unexpected error: {error}"
    );
}

#[tokio::test]
#[ignore = "requires VALLED_TEST_DATABASE_URL"]
async fn a_promoted_service_runner_installs_its_binding_as_schedulable() {
    use super::transform_catalog_test::{
        promote_vtransform_world, register_and_activate, unique_namespace,
    };
    let repository = crate::cli::connect(&connect_url()).await.unwrap();
    let namespace = unique_namespace();
    let world_id = format!("test-service-plan-{}", Uuid::now_v7());
    register_and_activate(&repository, &namespace, 1, "fact-candidate-v1").await;
    let deployment = promote_vtransform_world(&repository, &world_id, &namespace).await;

    // A service runner has no `plan.systems`; its binding must still become
    // scheduling authority, owned by the revision that installed it.
    let owner: Uuid = sqlx::query_scalar(
        "SELECT deployment_id FROM active_ecs_system_plans \
         WHERE world_id = $1 AND system_id = 'transform_table'",
    )
    .bind(&world_id)
    .fetch_one(repository.pool())
    .await
    .unwrap();
    assert_eq!(owner, deployment.deployment_id);
    let service = repository
        .resolve_active_native_service(&world_id, "transform_table")
        .await
        .unwrap();
    assert_eq!(service.deployment_id, deployment.deployment_id);
    assert_eq!(
        service.native.descriptor.service_id.as_str(),
        "valle:vtransform"
    );
}

#[tokio::test]
#[ignore = "requires VALLED_TEST_DATABASE_URL"]
async fn promotion_rechecks_transforms_and_a_refusal_keeps_the_old_revision_active() {
    use super::transform_catalog_test::{
        promote_vtransform_world, register_and_activate, unique_namespace, vtransform_descriptor,
        vtransform_source,
    };
    let repository = crate::cli::connect(&connect_url()).await.unwrap();
    let namespace = unique_namespace();
    let world_id = format!("test-transform-promote-{}", Uuid::now_v7());
    register_and_activate(&repository, &namespace, 1, "fact-candidate-v1").await;
    let active = promote_vtransform_world(&repository, &world_id, &namespace).await;

    // A second revision of the world is staged while the catalog is
    // compatible...
    let (submission, digest, _manifest, deployments) = compile_and_stage_with_services(
        &repository,
        &vtransform_source(&world_id, &namespace),
        &[vtransform_descriptor()],
    )
    .await
    .unwrap();
    let candidate = &deployments[0];
    let actuator = TestActuator::healthy();
    mark_healthy(&repository, &actuator, candidate)
        .await
        .unwrap();

    // ...then the operator activates a revision the binding cannot run, so
    // the namespace has nothing compatible left by promotion time.
    register_and_activate(&repository, &namespace, 2, "unrelated-output").await;
    let error = repository
        .promote_manifest_deployments(submission.id, &digest, &deployments)
        .await
        .expect_err("promotion must recheck the transform catalog");
    assert!(error.to_string().contains("no active transform"), "{error}");

    // The whole promotion rolled back: the old revision still routes work.
    assert_eq!(
        activation_state(&repository, active.deployment_id).await,
        "active"
    );
    assert_eq!(
        activation_state(&repository, candidate.deployment_id).await,
        "candidate"
    );
    let owner: Uuid = sqlx::query_scalar(
        "SELECT deployment_id FROM active_ecs_system_plans \
         WHERE world_id = $1 AND system_id = 'transform_table'",
    )
    .bind(&world_id)
    .fetch_one(repository.pool())
    .await
    .unwrap();
    assert_eq!(owner, active.deployment_id);

    // The daemon then aborts the refused candidate without touching the
    // active revision.
    repository
        .abort_manifest_deployments(
            submission.id,
            &digest,
            Some(&actuator),
            &deployments,
            "promotion refused",
        )
        .await
        .unwrap();
    assert_eq!(
        activation_state(&repository, candidate.deployment_id).await,
        "inactive"
    );
    assert_eq!(
        activation_state(&repository, active.deployment_id).await,
        "active"
    );
}
