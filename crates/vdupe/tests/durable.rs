//! Opt-in real PostgreSQL + JetStream test; see README for local services.
mod common;
use anyhow::{Context, Result};
use async_nats::jetstream::{
    self,
    consumer::{AckPolicy, PullConsumer, pull},
};
use common::*;
use futures_util::StreamExt;
use sqlx::{Executor, postgres::PgPoolOptions};
use std::time::Duration;
use vdupe::{fetch::Authority, postgres::FetchStore};

async fn wait_status(store: &FetchStore, key: &str, completed: bool) -> Result<()> {
    tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            if let Some(status) = store.status(key).await?
                && status.published
                && status.completed == completed
            {
                return Ok::<_, anyhow::Error>(());
            }
            tokio::time::sleep(Duration::from_millis(30)).await;
        }
    })
    .await
    .context("timed out waiting for fetch state")??;
    Ok(())
}
async fn work_consumer(js: &jetstream::Context, a: &Authority) -> Result<PullConsumer> {
    let stream = js
        .get_stream(js.stream_by_subject(&a.work_subject).await?)
        .await?;
    Ok(stream
        .get_or_create_consumer(
            "test-worker",
            pull::Config {
                durable_name: Some("test-worker".into()),
                ack_policy: AckPolicy::Explicit,
                filter_subject: a.work_subject.clone(),
                ..Default::default()
            },
        )
        .await?)
}

#[tokio::test]
#[ignore = "requires VDUPE_TEST_DATABASE_URL, VDUPE_TEST_NATS_URL and VDUPE_TEST_NATS_TOKEN"]
async fn durable_fetch_lifecycle() -> Result<()> {
    let db = std::env::var("VDUPE_TEST_DATABASE_URL")?;
    let url = std::env::var("VDUPE_TEST_NATS_URL")?;
    let token = std::env::var("VDUPE_TEST_NATS_TOKEN")?;
    let suffix = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)?
        .as_nanos()
        .to_string();
    let schema = format!("vdupe_test_{suffix}");
    let admin = PgPoolOptions::new().connect(&db).await?;
    admin
        .execute(format!("CREATE SCHEMA {schema}").as_str())
        .await?;
    let search_path = format!("SET search_path TO {schema}");
    let pool = PgPoolOptions::new()
        .max_connections(8)
        .after_connect(move |conn, _| {
            let statement = search_path.clone();
            Box::pin(async move {
                conn.execute(statement.as_str()).await?;
                Ok(())
            })
        })
        .connect(&db)
        .await?;
    let store = FetchStore::from_pool(pool.clone());
    store.migrate().await?;
    store.migrate().await?;
    let mut a = authority();
    a.namespace = format!("test-{suffix}");
    a.consumer_name = format!("test-{suffix}");
    a.input_subject = format!("vdupe.test.{suffix}.fetch");
    a.work_subject = format!("vdupe.test.{suffix}.work");
    a.result_subject = format!("vdupe.test.{suffix}.result");
    a.dead_letter_subject = format!("vdupe.test.{suffix}.dlq");
    let js = vdupe::nats::connect(&url, None, Some(token), false).await?;

    // Racing overlapping batches insert exactly once, including duplicates
    // inside each batch. New connections must see the persisted claims.
    let b = batch(&a, &['3', '4', '3']);
    let (first, second) = tokio::join!(store.admit(&a, &b), store.admit(&a, &b));
    assert_eq!(first?.inserted + second?.inserted, 2);
    let reopened = FetchStore::from_pool(pool.clone());
    assert_eq!(reopened.admit(&a, &b).await?.duplicates, 3);
    let key = a.key(&request('3'))?;
    let original_job = store.status(&key).await?.unwrap().job_id;

    // No broker stream -> publish cannot be marked successful.
    assert!(store.relay_one(&a, &js).await.is_err());
    assert!(!store.status(&key).await?.unwrap().published);

    // An actual outbox write failure rolls the claim back too.
    pool.execute("CREATE FUNCTION reject_outbox() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN RAISE EXCEPTION 'injected outbox failure'; END $$").await?;
    pool.execute("CREATE TRIGGER reject_outbox BEFORE INSERT ON vdupe_outbox FOR EACH ROW EXECUTE FUNCTION reject_outbox()").await?;
    assert!(store.admit(&a, &batch(&a, &['5'])).await.is_err());
    assert!(store.status(&a.key(&request('5'))?).await?.is_none());
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM vdupe_fetches")
        .fetch_one(&pool)
        .await?;
    assert_eq!(count, 2);
    pool.execute("DROP TRIGGER reject_outbox ON vdupe_outbox")
        .await?;

    // A rejected member prevents a partial batch admission.
    let mut invalid = batch(&a, &['5', '6']);
    invalid.candidates[1].work.tram_id = "foreign-tram".into();
    assert!(store.admit(&a, &invalid).await.is_err());
    assert!(store.status(&a.key(&request('5'))?).await?.is_none());

    vdupe::nats::init_streams(&js, &a).await?;
    let worker = work_consumer(&js, &a).await?;
    let server = tokio::spawn(vdupe::nats::run(store.clone(), a.clone(), js.clone()));
    let payload = serde_json::to_vec(&batch(&a, &['3', '4', '5', '5']))?;
    for _ in 0..2 {
        js.publish(a.input_subject.clone(), payload.clone().into())
            .await?
            .await?;
    }
    wait_status(&store, &a.key(&request('5'))?, false).await?;
    wait_status(&store, &key, false).await?;

    // Real WorkEnvelope deliveries, no extra jobs for duplicate submissions.
    let mut messages = worker
        .fetch()
        .max_messages(3)
        .expires(Duration::from_secs(3))
        .messages()
        .await?;
    let mut ids = std::collections::BTreeSet::new();
    while let Some(message) = messages.next().await {
        let message = message.map_err(|e| anyhow::anyhow!(e.to_string()))?;
        let work: valle_core::transport::WorkEnvelope = serde_json::from_slice(&message.payload)?;
        assert!(ids.insert(work.job.id.clone()));
        assert_eq!(work.job.idempotency_key, work.job.id);
        message
            .double_ack()
            .await
            .map_err(|e| anyhow::anyhow!(e.to_string()))?;
    }
    assert_eq!(ids.len(), 3);
    assert!(ids.contains(&original_job));
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM vdupe_outbox")
        .fetch_one(&pool)
        .await?;
    assert_eq!(count, 3);

    // Simulate crash after broker ACK but before DB commit: same message ID is
    // replayed, not a newly minted job. JetStream suppresses it in its window.
    sqlx::query("UPDATE vdupe_outbox SET published_at = NULL WHERE fetch_key = $1")
        .bind(&key)
        .execute(&pool)
        .await?;
    wait_status(&store, &key, false).await?;
    let stream = js
        .get_stream(js.stream_by_subject(&a.work_subject).await?)
        .await?;
    assert_eq!(stream.cached_info().state.messages, 3);

    // Retry retains the claim, creates one fresh generation, and fences old results.
    let new_job = store.retry(&a, &key).await?;
    assert_ne!(new_job, original_job);
    assert!(!store.complete(&a, &result(&a, &original_job)).await?);
    assert!(!store.status(&key).await?.unwrap().completed);
    wait_status(&store, &key, false).await?;
    let current_result = result(&a, &new_job);
    js.publish(
        a.result_subject.clone(),
        serde_json::to_vec(&current_result)?.into(),
    )
    .await?
    .await?;
    wait_status(&store, &key, true).await?;
    assert!(!store.complete(&a, &current_result).await?);
    assert!(store.retry(&a, &key).await.is_err());
    let mut empty = result(&a, &new_job);
    empty.outputs.clear();
    assert!(store.complete(&a, &empty).await.is_err());

    // Poison envelope is durably quarantined before termination.
    js.publish(a.input_subject.clone(), b"not-json".to_vec().into())
        .await?
        .await?;
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let stream = js
                .get_stream(js.stream_by_subject(&a.dead_letter_subject).await?)
                .await?;
            if stream.cached_info().state.messages == 1 {
                return Ok::<_, anyhow::Error>(());
            }
            tokio::time::sleep(Duration::from_millis(30)).await;
        }
    })
    .await??;

    // Restart and resend: ledger survives process lifecycle and batch replay.
    server.abort();
    let _ = server.await;
    let server = tokio::spawn(vdupe::nats::run(store.clone(), a.clone(), js.clone()));
    js.publish(a.input_subject.clone(), payload.into())
        .await?
        .await?;
    let new_key = a.key(&request('6'))?;
    js.publish(
        a.input_subject.clone(),
        serde_json::to_vec(&batch(&a, &['6']))?.into(),
    )
    .await?
    .await?;
    wait_status(&store, &new_key, false).await?;
    assert_eq!(store.status(&key).await?.unwrap().job_id, new_job);
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM vdupe_fetches")
        .fetch_one(&pool)
        .await?;
    assert_eq!(count, 4);
    server.abort();
    let _ = server.await;
    for subject in [
        &a.input_subject,
        &a.work_subject,
        &a.result_subject,
        &a.dead_letter_subject,
    ] {
        js.delete_stream(js.stream_by_subject(subject).await?)
            .await?;
    }
    pool.close().await;
    admin
        .execute(format!("DROP SCHEMA {schema} CASCADE").as_str())
        .await?;
    admin.close().await;
    Ok(())
}
