//! Live integration test proving the event-driven runtime-status path
//! end-to-end: a published `RuntimeEventEnvelope` is durably consumed by
//! `valled`'s NATS JetStream consumer and projected transactionally into
//! PostgreSQL, redelivery of the same event is harmless, and a later
//! `Stopped` removes the instance from the healthy count.
//!
//! Marked `#[ignore]` so standard `cargo test` does not require a live NATS
//! server or PostgreSQL. Run explicitly with:
//! `cargo test --test runtime_events_integration -- --ignored`

use std::{sync::Arc, time::Duration};

use tokio::sync::watch;
use uuid::Uuid;
use valle_core::{
    objects::ContentDigest,
    runtime_status::{RuntimeEventEnvelope, RuntimeEventKind, RuntimeInstanceIdentity},
};
use valled::transport::runtime_events::{
    DeadlineMonitor, RuntimeEventConsumer, RuntimeEventsConfig, ensure_runtime_events_topology,
};

const DIGEST_HEX: &str = "abcdef0123456789abcdef0123456789abcdef0123456789abcdef01234567";

async fn fixture_deployment(pool: &sqlx::PgPool, world_id: &str) -> Uuid {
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
    sqlx::query(
        "INSERT INTO deployment_workers \
         (deployment_id, manifest_digest, worker_id, worker_kind, minimum_replicas, baseline_replicas, maximum_replicas, desired_replicas, plan_digest, status) \
         VALUES ($1, $2, 'extract', 'runner', 0, 1, 4, 1, $3, 'starting')",
    )
    .bind(deployment_id)
    .bind(&digest)
    .bind(DIGEST_HEX)
    .execute(pool)
    .await
    .unwrap();

    deployment_id
}

fn envelope(
    deployment_id: Uuid,
    world_id: &str,
    sequence: u64,
    kind: RuntimeEventKind,
) -> RuntimeEventEnvelope {
    RuntimeEventEnvelope {
        schema_version: valle_core::runtime_status::RUNTIME_EVENT_SCHEMA_VERSION,
        event_id: format!("inst-a:runtime:{sequence}"),
        sequence,
        occurred_unix_ms: 1_700_000_000_000 + sequence,
        deployment_id: deployment_id.to_string(),
        world_id: world_id.to_string(),
        runner_id: "extract".into(),
        plan_digest: ContentDigest::blake3(DIGEST_HEX).unwrap(),
        runtime_kind: "docker".into(),
        instance: RuntimeInstanceIdentity {
            instance_id: "inst-a".into(),
            instance_name: format!("valle-{world_id}-extract-0"),
            replica: Some(0),
        },
        event: kind,
    }
}

async fn publish(jetstream: &async_nats::jetstream::Context, envelope: &RuntimeEventEnvelope) {
    let payload = serde_json::to_vec(envelope).unwrap();
    let mut headers = async_nats::HeaderMap::new();
    headers.insert("Nats-Msg-Id", envelope.event_id.as_str());
    jetstream
        .publish_with_headers(envelope.subject(), headers, payload.into())
        .await
        .unwrap()
        .await
        .unwrap();
}

/// Runs the consumer for a bounded window so queued messages are drained,
/// then shuts it down cleanly.
async fn drain_for(consumer: Arc<RuntimeEventConsumer>, duration: Duration) {
    let (tx, rx) = watch::channel(false);
    let handle = tokio::spawn(async move { consumer.run(rx).await });
    tokio::time::sleep(duration).await;
    tx.send(true).ok();
    tokio::time::timeout(Duration::from_secs(5), handle)
        .await
        .expect("consumer did not shut down promptly")
        .unwrap()
        .unwrap();
}

#[tokio::test]
#[ignore = "requires live NATS and PostgreSQL"]
async fn published_runtime_events_are_consumed_and_projected_idempotently() {
    let db_url = std::env::var("VALLED_TEST_DATABASE_URL")
        .expect("VALLED_TEST_DATABASE_URL must be set for this test");
    let nats_url = std::env::var("NATS_URL").unwrap_or_else(|_| "nats://127.0.0.1:4222".into());

    let repository = valled::cli::connect(&db_url).await.unwrap();
    let nats_client = async_nats::connect(&nats_url).await.unwrap();
    let jetstream = async_nats::jetstream::new(nats_client);

    let consumer = ensure_runtime_events_topology(&jetstream, &RuntimeEventsConfig::default())
        .await
        .unwrap();
    let deadlines = DeadlineMonitor::new(Arc::new(repository.clone()), Duration::from_secs(3600));
    let runtime_consumer = Arc::new(RuntimeEventConsumer::new(
        consumer,
        jetstream.clone(),
        repository.clone(),
        deadlines,
    ));

    let world_id = format!("test-runtime-events-{}", Uuid::now_v7());
    let deployment_id = fixture_deployment(repository.pool(), &world_id).await;

    // 1 & 2: publish Started, then Ready.
    publish(
        &jetstream,
        &envelope(deployment_id, &world_id, 1, RuntimeEventKind::Started),
    )
    .await;
    publish(
        &jetstream,
        &envelope(deployment_id, &world_id, 2, RuntimeEventKind::Ready),
    )
    .await;

    // 3: wait for valled's consumer to apply both.
    drain_for(Arc::clone(&runtime_consumer), Duration::from_secs(2)).await;

    // 4: verify projected runner/deployment status.
    let runner_status: String = sqlx::query_scalar(
        "SELECT status FROM deployment_workers WHERE deployment_id = $1 AND worker_id = 'extract'",
    )
    .bind(deployment_id)
    .fetch_one(repository.pool())
    .await
    .unwrap();
    assert_eq!(runner_status, "healthy");
    let deployment_status: String =
        sqlx::query_scalar("SELECT status FROM system_deployments WHERE id = $1")
            .bind(deployment_id)
            .fetch_one(repository.pool())
            .await
            .unwrap();
    assert_eq!(deployment_status, "healthy");

    // 5 & 6: republish the same `Ready` event; the projection must not change.
    publish(
        &jetstream,
        &envelope(deployment_id, &world_id, 2, RuntimeEventKind::Ready),
    )
    .await;
    drain_for(Arc::clone(&runtime_consumer), Duration::from_secs(2)).await;

    let inbox_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM runtime_event_inbox WHERE deployment_id = $1 AND worker_id = 'extract'",
    )
    .bind(deployment_id)
    .fetch_one(repository.pool())
    .await
    .unwrap();
    assert_eq!(
        inbox_count, 2,
        "the duplicate publish must not add a second inbox row"
    );

    // 7: publish Stopped.
    publish(
        &jetstream,
        &envelope(deployment_id, &world_id, 3, RuntimeEventKind::Stopped),
    )
    .await;
    drain_for(runtime_consumer, Duration::from_secs(2)).await;

    // 8: verify the instance is no longer counted as healthy.
    let observation_status: String = sqlx::query_scalar(
        "SELECT status FROM runtime_observations WHERE deployment_id = $1 AND worker_id = 'extract' AND instance_id = 'inst-a'",
    )
    .bind(deployment_id)
    .fetch_one(repository.pool())
    .await
    .unwrap();
    assert_eq!(observation_status, "stopped");
}
