//! Opt-in real PostgreSQL + JetStream test for page admission.
//! Uses the same VDUPE_TEST_* variables as `tests/durable.rs`.
mod page_common;
use anyhow::{Context, Result};
use async_nats::jetstream::{
    self,
    consumer::{AckPolicy, pull},
    stream,
};
use chrono::Utc;
use futures_util::StreamExt;
use page_common::*;
use sqlx::{Executor, postgres::PgPoolOptions};
use std::time::Duration;
use vcapture::{
    capture::{CaptureReceipt, FailureCode, FetchFailure, ParquetLocation},
    page::{PageWork, SIGNATURE_HEADER, capture_id},
};
use vdupe::{page::PageAuthority, page_store::PageStatus, postgres::FetchStore};

async fn wait_for<F, Fut>(what: &str, mut check: F) -> Result<()>
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = Result<bool>>,
{
    tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            if check().await? {
                return Ok::<_, anyhow::Error>(());
            }
            tokio::time::sleep(Duration::from_millis(30)).await;
        }
    })
    .await
    .with_context(|| format!("timed out waiting for {what}"))?
}

async fn status(store: &FetchStore, key: &str) -> Result<PageStatus> {
    store.page_status(key).await?.context("missing page status")
}

fn receipt(a: &PageAuthority, key: &str, job_id: &str) -> CaptureReceipt {
    CaptureReceipt {
        schema_version: 1,
        capture_id: capture_id(key).unwrap(),
        fetch_key: key.into(),
        job_id: job_id.into(),
        attempt_id: "attempt-1".into(),
        namespace: a.namespace.clone(),
        warc_record_id: "<urn:uuid:00000000-0000-8000-8000-000000000000>".into(),
        payload_sha256: "a".repeat(64),
        payload_bytes: 10,
        warc_record_sha256: "b".repeat(64),
        warc_record_bytes: 400,
        parquet: ParquetLocation {
            store: "evidence".into(),
            key: "captures/x.parquet".into(),
            row: 0,
        },
        index_key: "index/x.json".into(),
        committed_at: Utc::now(),
    }
}

fn failure(key: &str, job_id: &str) -> FetchFailure {
    FetchFailure {
        schema_version: 1,
        fetch_key: key.into(),
        capture_id: capture_id(key).unwrap(),
        job_id: job_id.into(),
        attempt_id: "attempt-1".into(),
        code: FailureCode::RedirectDenied,
        detail: "redirect to a host outside the target alias".into(),
        failed_at: Utc::now(),
    }
}

async fn publish_signed(
    js: &jetstream::Context,
    subject: &str,
    payload: Vec<u8>,
    signature: Option<String>,
) -> Result<()> {
    let mut headers = async_nats::HeaderMap::new();
    if let Some(signature) = signature {
        headers.insert(SIGNATURE_HEADER, signature.as_str());
    }
    js.publish_with_headers(subject.to_owned(), headers, payload.into())
        .await?
        .await?;
    Ok(())
}

#[tokio::test]
#[ignore = "requires VDUPE_TEST_DATABASE_URL, VDUPE_TEST_NATS_URL and VDUPE_TEST_NATS_TOKEN"]
async fn durable_page_admission_lifecycle() -> Result<()> {
    let db = std::env::var("VDUPE_TEST_DATABASE_URL")?;
    let url = std::env::var("VDUPE_TEST_NATS_URL")?;
    let token = std::env::var("VDUPE_TEST_NATS_TOKEN")?;
    let suffix = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)?
        .as_nanos()
        .to_string();
    let schema = format!("vdupe_page_test_{suffix}");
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

    let dir = tempdir();
    let a = authority(dir.path(), &suffix);
    let loaded = a.clone().load()?;
    let js = vdupe::nats::connect(&url, None, Some(token), false).await?;

    // Racing duplicate submissions of one observation admit it exactly once.
    let window1 = submission(vec![job("/index.html", "w1"), job("/index.html", "w1")]);
    let (payload, signature) = signed(&window1);
    let (first, second) = tokio::join!(
        store.admit_pages(&loaded, &payload, Some(&signature)),
        store.admit_pages(&loaded, &payload, Some(&signature))
    );
    assert_eq!(first?.inserted + second?.inserted, 1);
    let key1 = a.key(&job("/index.html", "w1"))?;

    // Claim + outbox are one statement: an outbox failure leaves no claim.
    pool.execute("CREATE FUNCTION reject_outbox() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN RAISE EXCEPTION 'injected'; END $$").await?;
    pool.execute("CREATE TRIGGER reject_outbox BEFORE INSERT ON vdupe_page_outbox FOR EACH ROW EXECUTE FUNCTION reject_outbox()").await?;
    let (p, s) = signed(&submission(vec![job("/rolled-back", "w1")]));
    assert!(store.admit_pages(&loaded, &p, Some(&s)).await.is_err());
    assert!(
        store
            .page_status(&a.key(&job("/rolled-back", "w1"))?)
            .await?
            .is_none()
    );
    pool.execute("DROP TRIGGER reject_outbox ON vdupe_page_outbox")
        .await?;

    // Streams; the receipt stream normally belongs to vnet.
    vdupe::page_nats::init_page_streams(&js, &a).await?;
    js.get_or_create_stream(stream::Config {
        name: format!("VNET_PAGETEST_{suffix}_RECEIPT"),
        subjects: vec![a.receipt_subject.clone()],
        storage: stream::StorageType::File,
        discard: stream::DiscardPolicy::New,
        ..Default::default()
    })
    .await?;
    let work_stream = js
        .get_stream(js.stream_by_subject(&a.work_subject).await?)
        .await?;
    let worker = work_stream
        .get_or_create_consumer(
            "test-vproxy",
            pull::Config {
                durable_name: Some("test-vproxy".into()),
                ack_policy: AckPolicy::Explicit,
                filter_subject: a.work_subject.clone(),
                ..Default::default()
            },
        )
        .await?;
    let server = tokio::spawn(vdupe::page_nats::run_pages(
        store.clone(),
        loaded.clone(),
        js.clone(),
    ));

    // Over the broker: the same observation twice more, then a later window.
    publish_signed(
        &js,
        &a.input_subject,
        payload.clone(),
        Some(signature.clone()),
    )
    .await?;
    let (later, later_sig) = signed(&submission(vec![job("/index.html", "w2")]));
    publish_signed(&js, &a.input_subject, later, Some(later_sig)).await?;
    let key2 = a.key(&job("/index.html", "w2"))?;
    wait_for("both windows published", || async {
        Ok(store.page_status(&key2).await?.is_some_and(|s| s.published)
            && status(&store, &key1).await?.published)
    })
    .await?;

    // Exactly two admitted work messages, with stable job IDs and capture IDs.
    let mut messages = worker
        .fetch()
        .max_messages(10)
        .expires(Duration::from_secs(2))
        .messages()
        .await?;
    let mut works = Vec::new();
    while let Some(message) = messages.next().await {
        let message = message.map_err(|e| anyhow::anyhow!(e.to_string()))?;
        let work: PageWork = serde_json::from_slice(&message.payload)?;
        work.validate()?;
        works.push(work);
        message
            .ack()
            .await
            .map_err(|e| anyhow::anyhow!(e.to_string()))?;
    }
    assert_eq!(works.len(), 2);
    assert_ne!(works[0].capture_id, works[1].capture_id);
    let work1 = works.iter().find(|w| w.fetch_key == key1).unwrap();
    assert_eq!(work1.job_id, PageWork::job_id_for(&key1, 0));

    // Unsigned / forged submissions are quarantined, not admitted.
    let (forged, _) = signed(&submission(vec![job("/forged", "w1")]));
    publish_signed(&js, &a.input_subject, forged.clone(), None).await?;
    let bad_sig = vcapture::page::sign_submission(&[3u8; 32], &forged)?;
    publish_signed(&js, &a.input_subject, forged, Some(bad_sig)).await?;
    wait_for("forged submissions quarantined", || async {
        let dlq = js
            .get_stream(js.stream_by_subject(&a.dead_letter_subject).await?)
            .await?;
        Ok(dlq.cached_info().state.messages == 2)
    })
    .await?;
    assert!(
        store
            .page_status(&a.key(&job("/forged", "w1"))?)
            .await?
            .is_none()
    );

    // A failure for a superseded generation is fenced; the current one records.
    let job1 = work1.job_id.clone();
    let new_job = store.retry_page(&a, &key1).await?;
    assert!(!store.fail_page(&a, &failure(&key1, &job1)).await?);
    js.publish(
        a.failure_subject.clone(),
        serde_json::to_vec(&failure(&key1, &new_job))?.into(),
    )
    .await?
    .await?;
    wait_for("current failure recorded", || async {
        Ok(status(&store, &key1).await?.failed)
    })
    .await?;
    assert!(!status(&store, &key1).await?.completed);

    // Operator retry clears the failure; the receipt (from any generation,
    // same capture ID) completes it; duplicates are no-ops.
    let retried = store.retry_page(&a, &key1).await?;
    let st = status(&store, &key1).await?;
    assert!(!st.failed && st.job_id == retried && st.generation == 2);
    assert_eq!(st.capture_id, capture_id(&key1)?);
    let r = receipt(&a, &key1, &retried);
    js.publish(a.receipt_subject.clone(), serde_json::to_vec(&r)?.into())
        .await?
        .await?;
    wait_for("receipt completes fetch", || async {
        Ok(status(&store, &key1).await?.completed)
    })
    .await?;
    assert!(!store.complete_page(&a, &r).await?);
    assert_eq!(status(&store, &key1).await?.receipt.unwrap(), r);
    assert!(
        store.retry_page(&a, &key1).await.is_err(),
        "completed cannot retry"
    );

    // A receipt whose capture ID does not match the fetch key is rejected.
    let mut wrong = receipt(&a, &key2, "x");
    wrong.capture_id = capture_id(&key1)?;
    assert!(store.complete_page(&a, &wrong).await.is_err());
    assert!(!status(&store, &key2).await?.completed);

    let summary = store.page_summary(&a.namespace).await?;
    assert_eq!(
        (summary.admitted, summary.completed, summary.failed),
        (2, 1, 0)
    );

    server.abort();
    let _ = server.await;
    for subject in [
        &a.input_subject,
        &a.work_subject,
        &a.receipt_subject,
        &a.failure_subject,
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
