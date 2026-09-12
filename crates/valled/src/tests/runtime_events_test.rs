//! Database-backed tests for the event-driven runtime status projection
//! (`PostgresRepository::apply_runtime_event`). Mirrors the fixture style in
//! `reconcile_test.rs`: every test needs a live database and is `#[ignore]`d
//! accordingly.

use uuid::Uuid;
use valle_core::{
    objects::ContentDigest,
    runtime_status::{RuntimeEventEnvelope, RuntimeEventKind, RuntimeInstanceIdentity},
};

use crate::data::pgsql::pgpieces::runtime::RuntimeEventOutcome;

const DIGEST_HEX: &str = "abcdef0123456789abcdef0123456789abcdef0123456789abcdef01234567";

async fn fixture_deployment(pool: &sqlx::PgPool, world_id: &str, runners: &[(&str, i32)]) -> Uuid {
    let digest = format!("digest-{}", Uuid::now_v7());
    let deployment_id = Uuid::now_v7();

    sqlx::query(
        "INSERT INTO system_manifests (digest, source_digest, source_size, manifest_size, manifest) \
         VALUES ($1, 'src', 10, 10, '{}')",
    )
    .bind(&digest)
    .execute(pool)
    .await
    .unwrap();

    sqlx::query(
        "INSERT INTO system_manifest_systems (manifest_digest, system_id, ordinal) VALUES ($1, $2, 0)",
    )
    .bind(&digest)
    .bind(world_id)
    .execute(pool)
    .await
    .unwrap();

    sqlx::query(
        "INSERT INTO system_deployments (id, manifest_digest, system_id, tenant_id, target_cohort, desired_state, activation_state, status, revision) \
         VALUES ($1, $2, $3, 'system', 'default', 'running', 'active', 'starting', 1)",
    )
    .bind(deployment_id)
    .bind(&digest)
    .bind(world_id)
    .execute(pool)
    .await
    .unwrap();

    for (runner_id, desired_replicas) in runners {
        sqlx::query(
            "INSERT INTO deployment_workers \
             (deployment_id, manifest_digest, worker_id, worker_kind, minimum_replicas, baseline_replicas, maximum_replicas, desired_replicas, plan_digest, status) \
             VALUES ($1, $2, $3, 'runner', 0, $4, 4, $4, $5, 'starting')",
        )
        .bind(deployment_id)
        .bind(&digest)
        .bind(runner_id)
        .bind(desired_replicas)
        .bind(DIGEST_HEX)
        .execute(pool)
        .await
        .unwrap();
    }

    deployment_id
}

fn envelope(
    deployment_id: Uuid,
    world_id: &str,
    runner_id: &str,
    instance_id: &str,
    sequence: u64,
    kind: RuntimeEventKind,
) -> RuntimeEventEnvelope {
    RuntimeEventEnvelope {
        schema_version: valle_core::runtime_status::RUNTIME_EVENT_SCHEMA_VERSION,
        event_id: format!("{instance_id}:runtime:{sequence}"),
        sequence,
        occurred_unix_ms: 1_700_000_000_000 + sequence,
        deployment_id: deployment_id.to_string(),
        world_id: world_id.to_string(),
        runner_id: runner_id.to_string(),
        plan_digest: ContentDigest::blake3(DIGEST_HEX).unwrap(),
        runtime_kind: "docker".into(),
        instance: RuntimeInstanceIdentity {
            instance_id: instance_id.to_string(),
            instance_name: format!("valle-{world_id}-{runner_id}-{instance_id}"),
            replica: Some(0),
        },
        event: kind,
    }
}

async fn worker_status(pool: &sqlx::PgPool, deployment_id: Uuid, worker_id: &str) -> String {
    sqlx::query_scalar(
        "SELECT status FROM deployment_workers WHERE deployment_id = $1 AND worker_id = $2",
    )
    .bind(deployment_id)
    .bind(worker_id)
    .fetch_one(pool)
    .await
    .unwrap()
}

async fn deployment_status(pool: &sqlx::PgPool, deployment_id: Uuid) -> String {
    sqlx::query_scalar("SELECT status FROM system_deployments WHERE id = $1")
        .bind(deployment_id)
        .fetch_one(pool)
        .await
        .unwrap()
}

#[tokio::test]
#[ignore = "requires VALLED_TEST_DATABASE_URL"]
async fn started_ready_heartbeat_stopped_lifecycle() {
    let url = std::env::var("VALLED_TEST_DATABASE_URL")
        .expect("VALLED_TEST_DATABASE_URL must be set for database tests");
    let repository = crate::cli::connect(&url).await.unwrap();
    let world_id = format!("test-lifecycle-{}", Uuid::now_v7());
    let deployment_id = fixture_deployment(repository.pool(), &world_id, &[("extract", 1)]).await;

    let started = envelope(
        deployment_id,
        &world_id,
        "extract",
        "inst-a",
        1,
        RuntimeEventKind::Started,
    );
    let outcome = repository.apply_runtime_event(&started).await.unwrap();
    assert!(matches!(outcome, RuntimeEventOutcome::Applied { .. }));
    assert_eq!(
        worker_status(repository.pool(), deployment_id, "extract").await,
        "starting"
    );

    let ready = envelope(
        deployment_id,
        &world_id,
        "extract",
        "inst-a",
        2,
        RuntimeEventKind::Ready,
    );
    repository.apply_runtime_event(&ready).await.unwrap();
    assert_eq!(
        worker_status(repository.pool(), deployment_id, "extract").await,
        "healthy"
    );
    assert_eq!(
        deployment_status(repository.pool(), deployment_id).await,
        "healthy"
    );

    let heartbeat = envelope(
        deployment_id,
        &world_id,
        "extract",
        "inst-a",
        3,
        RuntimeEventKind::Heartbeat,
    );
    let outcome = repository.apply_runtime_event(&heartbeat).await.unwrap();
    assert!(matches!(outcome, RuntimeEventOutcome::Applied { .. }));

    let stopped = envelope(
        deployment_id,
        &world_id,
        "extract",
        "inst-a",
        4,
        RuntimeEventKind::Stopped,
    );
    let outcome = repository.apply_runtime_event(&stopped).await.unwrap();
    assert!(matches!(outcome, RuntimeEventOutcome::Applied { .. }));
    // The one instance is now `stopped`, so it no longer counts toward the
    // runner's healthy replicas; with no explicit failure recorded either,
    // it reads as still converging rather than failed.
    assert_eq!(
        worker_status(repository.pool(), deployment_id, "extract").await,
        "starting"
    );
}

#[tokio::test]
#[ignore = "requires VALLED_TEST_DATABASE_URL"]
async fn started_then_failed_marks_runner_and_deployment_failed() {
    let url = std::env::var("VALLED_TEST_DATABASE_URL")
        .expect("VALLED_TEST_DATABASE_URL must be set for database tests");
    let repository = crate::cli::connect(&url).await.unwrap();
    let world_id = format!("test-failed-{}", Uuid::now_v7());
    let deployment_id = fixture_deployment(repository.pool(), &world_id, &[("extract", 1)]).await;

    repository
        .apply_runtime_event(&envelope(
            deployment_id,
            &world_id,
            "extract",
            "inst-a",
            1,
            RuntimeEventKind::Started,
        ))
        .await
        .unwrap();

    let outcome = repository
        .apply_runtime_event(&envelope(
            deployment_id,
            &world_id,
            "extract",
            "inst-a",
            2,
            RuntimeEventKind::Failed {
                reason: "oom-killed".into(),
                retryable: true,
            },
        ))
        .await
        .unwrap();
    assert!(matches!(outcome, RuntimeEventOutcome::Applied { .. }));
    assert_eq!(
        worker_status(repository.pool(), deployment_id, "extract").await,
        "failed"
    );
    assert_eq!(
        deployment_status(repository.pool(), deployment_id).await,
        "failed"
    );

    let last_error: Option<String> = sqlx::query_scalar(
        "SELECT last_error FROM deployment_workers WHERE deployment_id = $1 AND worker_id = 'extract'",
    )
    .bind(deployment_id)
    .fetch_one(repository.pool())
    .await
    .unwrap();
    assert_eq!(last_error, Some("oom-killed".into()));
}

#[tokio::test]
#[ignore = "requires VALLED_TEST_DATABASE_URL"]
async fn duplicate_event_id_is_an_idempotent_no_op() {
    let url = std::env::var("VALLED_TEST_DATABASE_URL")
        .expect("VALLED_TEST_DATABASE_URL must be set for database tests");
    let repository = crate::cli::connect(&url).await.unwrap();
    let world_id = format!("test-dup-{}", Uuid::now_v7());
    let deployment_id = fixture_deployment(repository.pool(), &world_id, &[("extract", 1)]).await;

    let ready = envelope(
        deployment_id,
        &world_id,
        "extract",
        "inst-a",
        1,
        RuntimeEventKind::Ready,
    );
    let first = repository.apply_runtime_event(&ready).await.unwrap();
    assert!(matches!(first, RuntimeEventOutcome::Applied { .. }));

    let second = repository.apply_runtime_event(&ready).await.unwrap();
    assert_eq!(second, RuntimeEventOutcome::DuplicateEvent);
}

#[tokio::test]
#[ignore = "requires VALLED_TEST_DATABASE_URL"]
async fn out_of_order_and_duplicate_sequence_are_ignored() {
    let url = std::env::var("VALLED_TEST_DATABASE_URL")
        .expect("VALLED_TEST_DATABASE_URL must be set for database tests");
    let repository = crate::cli::connect(&url).await.unwrap();
    let world_id = format!("test-ooo-{}", Uuid::now_v7());
    let deployment_id = fixture_deployment(repository.pool(), &world_id, &[("extract", 1)]).await;

    repository
        .apply_runtime_event(&envelope(
            deployment_id,
            &world_id,
            "extract",
            "inst-a",
            5,
            RuntimeEventKind::Ready,
        ))
        .await
        .unwrap();
    assert_eq!(
        worker_status(repository.pool(), deployment_id, "extract").await,
        "healthy"
    );

    // A different, later-arriving event_id but an older sequence must not
    // regress state.
    let stale = envelope(
        deployment_id,
        &world_id,
        "extract",
        "inst-a",
        3,
        RuntimeEventKind::Failed {
            reason: "late and stale".into(),
            retryable: true,
        },
    );
    let outcome = repository.apply_runtime_event(&stale).await.unwrap();
    assert_eq!(outcome, RuntimeEventOutcome::StaleSequence);
    assert_eq!(
        worker_status(repository.pool(), deployment_id, "extract").await,
        "healthy",
        "an out-of-order event must not regress an already-healthy instance"
    );

    // The same sequence again (duplicate sequence, different event id) is
    // also ignored, not just an exact duplicate event_id.
    let same_sequence = envelope(
        deployment_id,
        &world_id,
        "extract",
        "inst-a",
        5,
        RuntimeEventKind::Failed {
            reason: "duplicate sequence".into(),
            retryable: true,
        },
    );
    let outcome = repository
        .apply_runtime_event(&same_sequence)
        .await
        .unwrap();
    assert_eq!(outcome, RuntimeEventOutcome::StaleSequence);
}

#[tokio::test]
#[ignore = "requires VALLED_TEST_DATABASE_URL"]
async fn plan_digest_mismatch_is_rejected() {
    let url = std::env::var("VALLED_TEST_DATABASE_URL")
        .expect("VALLED_TEST_DATABASE_URL must be set for database tests");
    let repository = crate::cli::connect(&url).await.unwrap();
    let world_id = format!("test-digest-{}", Uuid::now_v7());
    let deployment_id = fixture_deployment(repository.pool(), &world_id, &[("extract", 1)]).await;

    let mut mismatched = envelope(
        deployment_id,
        &world_id,
        "extract",
        "inst-a",
        1,
        RuntimeEventKind::Started,
    );
    mismatched.plan_digest = ContentDigest::blake3("1".repeat(64)).unwrap();

    let outcome = repository.apply_runtime_event(&mismatched).await.unwrap();
    match outcome {
        RuntimeEventOutcome::Rejected(reason) => assert!(reason.contains("plan digest")),
        other => panic!("expected a plan-digest rejection, got {other:?}"),
    }
    assert_eq!(
        worker_status(repository.pool(), deployment_id, "extract").await,
        "starting",
        "a plan-digest mismatch must not touch the recorded runner status"
    );
}

#[tokio::test]
#[ignore = "requires VALLED_TEST_DATABASE_URL"]
async fn unknown_deployment_and_unknown_runner_are_rejected() {
    let url = std::env::var("VALLED_TEST_DATABASE_URL")
        .expect("VALLED_TEST_DATABASE_URL must be set for database tests");
    let repository = crate::cli::connect(&url).await.unwrap();
    let world_id = format!("test-unknown-{}", Uuid::now_v7());

    let unknown_deployment = envelope(
        Uuid::now_v7(),
        &world_id,
        "extract",
        "inst-a",
        1,
        RuntimeEventKind::Started,
    );
    let outcome = repository
        .apply_runtime_event(&unknown_deployment)
        .await
        .unwrap();
    assert!(
        matches!(outcome, RuntimeEventOutcome::Rejected(reason) if reason.contains("unknown deployment"))
    );

    let deployment_id = fixture_deployment(repository.pool(), &world_id, &[("extract", 1)]).await;
    let unknown_runner = envelope(
        deployment_id,
        &world_id,
        "no-such-runner",
        "inst-a",
        1,
        RuntimeEventKind::Started,
    );
    let outcome = repository
        .apply_runtime_event(&unknown_runner)
        .await
        .unwrap();
    assert!(
        matches!(outcome, RuntimeEventOutcome::Rejected(reason) if reason.contains("unknown runner"))
    );
}

#[tokio::test]
#[ignore = "requires VALLED_TEST_DATABASE_URL"]
async fn late_heartbeat_after_undeploy_cannot_reactivate() {
    let url = std::env::var("VALLED_TEST_DATABASE_URL")
        .expect("VALLED_TEST_DATABASE_URL must be set for database tests");
    let repository = crate::cli::connect(&url).await.unwrap();
    let world_id = format!("test-late-heartbeat-{}", Uuid::now_v7());
    let deployment_id = fixture_deployment(repository.pool(), &world_id, &[("extract", 1)]).await;

    repository
        .apply_runtime_event(&envelope(
            deployment_id,
            &world_id,
            "extract",
            "inst-a",
            1,
            RuntimeEventKind::Ready,
        ))
        .await
        .unwrap();
    assert_eq!(
        deployment_status(repository.pool(), deployment_id).await,
        "healthy"
    );

    repository
        .request_undeploy_deployment(deployment_id)
        .await
        .unwrap();
    sqlx::query("UPDATE system_deployments SET status = 'stopped' WHERE id = $1")
        .bind(deployment_id)
        .execute(repository.pool())
        .await
        .unwrap();

    let late_heartbeat = envelope(
        deployment_id,
        &world_id,
        "extract",
        "inst-a",
        2,
        RuntimeEventKind::Heartbeat,
    );
    let outcome = repository
        .apply_runtime_event(&late_heartbeat)
        .await
        .unwrap();
    assert!(matches!(outcome, RuntimeEventOutcome::Rejected(_)));
    assert_eq!(
        deployment_status(repository.pool(), deployment_id).await,
        "stopped",
        "a late heartbeat must never reactivate a stopped deployment"
    );

    // A late `Stopped` for the same deployment is likewise a harmless no-op.
    let late_stopped = envelope(
        deployment_id,
        &world_id,
        "extract",
        "inst-a",
        3,
        RuntimeEventKind::Stopped,
    );
    let outcome = repository.apply_runtime_event(&late_stopped).await.unwrap();
    assert!(matches!(outcome, RuntimeEventOutcome::Rejected(_)));
    assert_eq!(
        deployment_status(repository.pool(), deployment_id).await,
        "stopped"
    );
}

#[tokio::test]
#[ignore = "requires VALLED_TEST_DATABASE_URL"]
async fn two_replicas_where_only_one_is_healthy_keeps_runner_starting() {
    let url = std::env::var("VALLED_TEST_DATABASE_URL")
        .expect("VALLED_TEST_DATABASE_URL must be set for database tests");
    let repository = crate::cli::connect(&url).await.unwrap();
    let world_id = format!("test-two-replicas-{}", Uuid::now_v7());
    let deployment_id = fixture_deployment(repository.pool(), &world_id, &[("extract", 2)]).await;

    repository
        .apply_runtime_event(&envelope(
            deployment_id,
            &world_id,
            "extract",
            "inst-a",
            1,
            RuntimeEventKind::Ready,
        ))
        .await
        .unwrap();
    repository
        .apply_runtime_event(&envelope(
            deployment_id,
            &world_id,
            "extract",
            "inst-b",
            1,
            RuntimeEventKind::Started,
        ))
        .await
        .unwrap();

    assert_eq!(
        worker_status(repository.pool(), deployment_id, "extract").await,
        "starting",
        "one healthy instance is not enough when two are desired"
    );
    assert_eq!(
        deployment_status(repository.pool(), deployment_id).await,
        "starting"
    );

    // The second replica fails outright: the runner (and deployment) must
    // become failed, not stay starting forever.
    repository
        .apply_runtime_event(&envelope(
            deployment_id,
            &world_id,
            "extract",
            "inst-b",
            2,
            RuntimeEventKind::Failed {
                reason: "crash looping".into(),
                retryable: true,
            },
        ))
        .await
        .unwrap();
    assert_eq!(
        worker_status(repository.pool(), deployment_id, "extract").await,
        "failed"
    );
    assert_eq!(
        deployment_status(repository.pool(), deployment_id).await,
        "failed"
    );
}

#[tokio::test]
#[ignore = "requires VALLED_TEST_DATABASE_URL"]
async fn runner_with_zero_desired_replicas_is_trivially_healthy() {
    let url = std::env::var("VALLED_TEST_DATABASE_URL")
        .expect("VALLED_TEST_DATABASE_URL must be set for database tests");
    let repository = crate::cli::connect(&url).await.unwrap();
    let world_id = format!("test-zero-desired-{}", Uuid::now_v7());
    let deployment_id = fixture_deployment(repository.pool(), &world_id, &[("extract", 0)]).await;

    // `extract` desires zero replicas, so it never receives a runtime event
    // (there is nothing running to report in) and its stored status column
    // is never revisited. Deployment aggregation must still treat it as
    // satisfied rather than waiting on it forever.
    sqlx::query(
        "INSERT INTO deployment_workers \
         (deployment_id, manifest_digest, worker_id, worker_kind, minimum_replicas, baseline_replicas, maximum_replicas, desired_replicas, plan_digest, status) \
         SELECT deployment_id, manifest_digest, 'sibling', 'runner', 0, 1, 4, 1, plan_digest, 'starting' \
         FROM deployment_workers WHERE deployment_id = $1 AND worker_id = 'extract'",
    )
    .bind(deployment_id)
    .execute(repository.pool())
    .await
    .unwrap();

    repository
        .apply_runtime_event(&envelope(
            deployment_id,
            &world_id,
            "sibling",
            "inst-a",
            1,
            RuntimeEventKind::Ready,
        ))
        .await
        .unwrap();

    // Deployment aggregation must treat the zero-replica `extract` runner as
    // satisfied, so the deployment becomes healthy once `sibling` is too.
    assert_eq!(
        deployment_status(repository.pool(), deployment_id).await,
        "healthy"
    );
}
