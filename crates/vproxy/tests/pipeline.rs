//! Opt-in end-to-end test: authenticated producer → vdupe → vproxy → vnet,
//! against real PostgreSQL and JetStream. Stores are local directories, or
//! MinIO when VPROXY_TEST_S3=1 (MINIO_* env as for vnet/vworker).
//!
//! VPROXY_TEST_DATABASE_URL=... VPROXY_TEST_NATS_URL=... VPROXY_TEST_NATS_TOKEN=... \
//!   cargo test -p vproxy --test pipeline -- --ignored --nocapture
mod support;

use async_nats::jetstream;
use futures_util::StreamExt;
use object_store::{ObjectStore, ObjectStoreExt, path::Path as ObjectPath};
use sha2::Digest;
use sqlx::{Executor, postgres::PgPoolOptions};
use std::{
    collections::BTreeMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use support::*;
use tokio::sync::Notify;
use vcapture::{
    capture::{CaptureReceipt, CaptureRef},
    instructions::TemplateRef,
    page::{PageFetchJob, PageFetchSubmission, PageMethod, SIGNATURE_HEADER, sign_submission},
};
use vdupe::{
    page::{PageAuthority, ProducerGrant},
    postgres::FetchStore,
};

const PRODUCER_KEY: &str = "e2e-producer-key-0123456789abcdef0123456789";

struct TempDir(std::path::PathBuf);
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn page_job(path: &str, window: &str) -> PageFetchJob {
    PageFetchJob {
        schema_version: 1,
        target: "docs".into(),
        method: PageMethod::Get,
        path: path.into(),
        user_agent_profile: "research".into(),
        capture_policy: "html".into(),
        observation_key: format!("docs-index@{window}"),
        instruction: TemplateRef::fetch_page(),
        producer_ref: Some(format!("deno-run-{}", unique())),
    }
}

async fn produce(js: &jetstream::Context, subject: &str, jobs: Vec<PageFetchJob>) {
    let submission = PageFetchSubmission {
        schema_version: 1,
        producer_id: "deno-simple".into(),
        jobs,
    };
    let payload = serde_json::to_vec(&submission).unwrap();
    let mut headers = async_nats::HeaderMap::new();
    headers.insert(
        SIGNATURE_HEADER,
        sign_submission(PRODUCER_KEY.as_bytes(), &payload)
            .unwrap()
            .as_str(),
    );
    js.publish_with_headers(subject.to_owned(), headers, payload.into())
        .await
        .unwrap()
        .await
        .unwrap();
}

#[derive(Clone, Default)]
struct Receipts(Arc<Mutex<Vec<CaptureReceipt>>>);

impl Receipts {
    fn count(&self, capture_id: &str) -> usize {
        self.0
            .lock()
            .unwrap()
            .iter()
            .filter(|r| r.capture_id == capture_id)
            .count()
    }
}

async fn watch_receipts(js: &jetstream::Context, subject: &str) -> Receipts {
    let receipts = Receipts::default();
    let stream = js
        .get_stream(js.stream_by_subject(subject).await.unwrap())
        .await
        .unwrap();
    let consumer: jetstream::consumer::PullConsumer = stream
        .create_consumer(jetstream::consumer::pull::Config {
            ack_policy: jetstream::consumer::AckPolicy::None,
            filter_subject: subject.to_owned(),
            ..Default::default()
        })
        .await
        .unwrap();
    let sink = receipts.clone();
    tokio::spawn(async move {
        let mut messages = consumer.messages().await.unwrap();
        while let Some(Ok(message)) = messages.next().await {
            sink.0
                .lock()
                .unwrap()
                .push(serde_json::from_slice(&message.payload).unwrap());
        }
    });
    receipts
}

async fn until<F: FnMut() -> Fut, Fut: std::future::Future<Output = bool>>(
    what: &str,
    timeout: Duration,
    mut check: F,
) {
    let deadline = Instant::now() + timeout;
    while !check().await {
        assert!(Instant::now() < deadline, "timed out: {what}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

async fn stream_messages(js: &jetstream::Context, subject: &str) -> u64 {
    let mut stream = js
        .get_stream(js.stream_by_subject(subject).await.unwrap())
        .await
        .unwrap();
    stream.info().await.unwrap().state.messages
}

async fn set_max_messages(js: &jetstream::Context, subject: &str, max: i64) {
    let mut stream = js
        .get_stream(js.stream_by_subject(subject).await.unwrap())
        .await
        .unwrap();
    let mut config = stream.info().await.unwrap().config.clone();
    config.max_messages = max;
    js.update_stream(config).await.unwrap();
}

/// Reads the Parquet row a receipt points at and re-validates its WARC record.
async fn verify_receipt_row(
    output: &Arc<dyn ObjectStore>,
    receipt: &CaptureReceipt,
) -> (CaptureRef, Vec<u8>) {
    use arrow_array::{Array, BinaryArray, StringArray};
    let bytes = output
        .get(&ObjectPath::from(receipt.parquet.key.as_str()))
        .await
        .unwrap()
        .bytes()
        .await
        .unwrap();
    let reader = parquet::arrow::arrow_reader::ParquetRecordBatchReaderBuilder::try_new(bytes)
        .unwrap()
        .build()
        .unwrap();
    let mut row = receipt.parquet.row as usize;
    for batch in reader {
        let batch = batch.unwrap();
        if row >= batch.num_rows() {
            row -= batch.num_rows();
            continue;
        }
        let column = |name: &str| batch.column_by_name(name).unwrap().clone();
        let ids = column("capture_id");
        let ids = ids.as_any().downcast_ref::<StringArray>().unwrap();
        assert_eq!(ids.value(row), receipt.capture_id);
        let refs = column("capture_ref");
        let capture: CaptureRef = serde_json::from_str(
            refs.as_any()
                .downcast_ref::<StringArray>()
                .unwrap()
                .value(row),
        )
        .unwrap();
        let records = column("warc_record");
        let record = records
            .as_any()
            .downcast_ref::<BinaryArray>()
            .unwrap()
            .value(row)
            .to_vec();
        vnet::warc_record::validate_record(&record, &capture, &receipt.warc_record_id).unwrap();
        assert_eq!(
            hex::encode(sha2::Sha256::digest(&record)),
            receipt.warc_record_sha256
        );
        return (capture, record);
    }
    panic!("receipt row not found in {}", receipt.parquet.key);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 6)]
#[ignore = "requires VPROXY_TEST_DATABASE_URL, VPROXY_TEST_NATS_URL and VPROXY_TEST_NATS_TOKEN"]
async fn producer_to_warc_receipt_end_to_end() {
    install_logs();
    let (nats_url, nats_token) = nats_env().expect("VPROXY_TEST_NATS_URL/TOKEN");
    let database_url = std::env::var("VPROXY_TEST_DATABASE_URL").expect("VPROXY_TEST_DATABASE_URL");
    let s3 = std::env::var("VPROXY_TEST_S3").is_ok_and(|v| v == "1");
    let suffix = unique();
    let dir = TempDir(std::env::temp_dir().join(format!("vcapture-e2e-{suffix}")));
    std::fs::create_dir_all(&dir.0).unwrap();
    let origin = upstream::start(&[upstream::HOST, "cdn.upstream.test"]).await;
    let client = async_nats::ConnectOptions::new()
        .token(nats_token.clone())
        .connect(&nats_url)
        .await
        .unwrap();
    let js = jetstream::new(client);

    // PostgreSQL: disposable schema for vdupe.
    let schema = format!("vcapture_e2e_{suffix}");
    let admin = PgPoolOptions::new().connect(&database_url).await.unwrap();
    admin
        .execute(format!("CREATE SCHEMA {schema}").as_str())
        .await
        .unwrap();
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
        .connect(&database_url)
        .await
        .unwrap();
    let store = FetchStore::from_pool(pool.clone());
    store.migrate().await.unwrap();

    // vdupe page authority (operator-owned), producer key file 0600.
    let authority = PageAuthority {
        namespace: format!("e2e-{suffix}"),
        dataset_revision: "pages-v1".into(),
        scope: valle_core::context::DataScope::Public,
        input_subject: format!("e2e.{suffix}.page.submit"),
        work_subject: format!("e2e.{suffix}.page.work"),
        receipt_subject: format!("e2e.{suffix}.vnet.receipt"),
        failure_subject: format!("e2e.{suffix}.page.failure"),
        dead_letter_subject: format!("e2e.{suffix}.page.dlq"),
        consumer_name: format!("e2e-{suffix}"),
        producers: BTreeMap::from([(
            "deno-simple".to_owned(),
            ProducerGrant {
                key_file: private_file(&dir.0, "producer.key", PRODUCER_KEY),
                targets: vec!["docs".into()],
                user_agent_profiles: vec!["research".into()],
                capture_policies: vec!["html".into()],
                templates: vec![TemplateRef::fetch_page()],
            },
        )]),
    };
    let token_file = private_file(&dir.0, "vnet-nats.token", &nats_token);
    let (staging_url, output_url) = if s3 {
        (
            "s3://vcapture-staging".to_owned(),
            "s3://vcapture-evidence".to_owned(),
        )
    } else {
        (
            format!("file://{}", dir.0.join("staging").display()),
            format!("file://{}", dir.0.join("evidence").display()),
        )
    };
    let vnet_config = vnet::config::HarvesterConfig {
        nats_url: nats_url.clone(),
        nats_token_file: Some(token_file),
        nats_credentials_file: None,
        allow_insecure_local: false,
        capture_subject: format!("e2e.{suffix}.vnet.capture"),
        receipt_subject: authority.receipt_subject.clone(),
        dead_letter_subject: format!("e2e.{suffix}.vnet.dlq"),
        consumer_name: format!("vnet-e2e-{suffix}"),
        staging_url: staging_url.clone(),
        staging_prefix: format!("e2e-{suffix}/staging"),
        output_url: output_url.clone(),
        output_prefix: format!("e2e-{suffix}/captures"),
        index_prefix: format!("e2e-{suffix}/index"),
        max_capture_bytes: 16 * 1024 * 1024,
        verify_concurrency: 8,
        batch_max_rows: 200,
        batch_max_bytes: 32 * 1024 * 1024,
        batch_flush_interval_ms: 500,
        ack_wait_seconds: 30,
        max_ack_pending: 1000,
        missing_object_attempts: 3,
    };
    vnet_config.validate().unwrap();
    // vdupe pins async-nats 0.44; it gets its own client, as in production.
    let vdupe_js = vdupe::nats::connect(&nats_url, None, Some(nats_token.clone()), false)
        .await
        .unwrap();
    vdupe::page_nats::init_page_streams(&vdupe_js, &authority)
        .await
        .unwrap();
    vnet::ingest::init_streams(&js, &vnet_config).await.unwrap();

    // Services.
    let loaded_authority = authority.clone().load().unwrap();
    let vdupe_task = tokio::spawn(vdupe::page_nats::run_pages(
        store.clone(),
        loaded_authority,
        vdupe_js.clone(),
    ));
    let names = Names {
        namespace: authority.namespace.clone(),
        work: authority.work_subject.clone(),
        capture: vnet_config.capture_subject.clone(),
        failure: authority.failure_subject.clone(),
        consumer: format!("vproxy-e2e-{suffix}"),
    };
    let settings = Settings {
        staging_url: s3.then(|| staging_url.clone()),
        staging_prefix: vnet_config.staging_prefix.clone(),
        ..Default::default()
    };
    let loaded = config(
        &dir.0,
        &names,
        &nats_url,
        &nats_token,
        origin.addr.port(),
        &origin.ca_pem,
        &settings,
    );
    let deps = vproxy::Dependencies::production(&loaded).unwrap();
    let vproxy = start(loaded, deps);

    let output = vnet::store::open(&output_url).unwrap();
    let output_down = Arc::new(AtomicBool::new(false));
    let flaky_output: Arc<dyn ObjectStore> = Arc::new(FlakyStore {
        inner: output.clone(),
        fail: output_down.clone(),
    });
    let staging = vnet::store::open(&staging_url).unwrap();
    let vnet_stop = Arc::new(Notify::new());
    let start_vnet = |stop: Arc<Notify>| {
        let harvester = vnet::pipeline::Harvester::new(
            vnet_config.clone(),
            js.clone(),
            staging.clone(),
            flaky_output.clone(),
        );
        tokio::spawn(async move { harvester.run(async move { stop.notified().await }).await })
    };
    let vnet_task = start_vnet(vnet_stop.clone());
    let receipts = watch_receipts(&js, &authority.receipt_subject).await;
    let completed = |key: String| {
        let store = store.clone();
        async move {
            store
                .page_status(&key)
                .await
                .unwrap()
                .is_some_and(|s| s.completed)
        }
    };

    // 1. Same observation submitted twice → one admitted fetch, one receipt.
    let first = page_job("/pages/ok", "2026-09-30T14:00:00Z");
    let key1 = authority.key(&first).unwrap();
    let started = Instant::now();
    produce(&js, &authority.input_subject, vec![first.clone()]).await;
    produce(
        &js,
        &authority.input_subject,
        vec![page_job("/pages/ok", "2026-09-30T14:00:00Z")],
    )
    .await;
    until("first observation receipt", Duration::from_secs(30), || {
        completed(key1.clone())
    })
    .await;
    println!(
        "window 1: submit → durable receipt in {:?}",
        started.elapsed()
    );
    let status1 = store.page_status(&key1).await.unwrap().unwrap();
    let receipt1 = status1.receipt.clone().unwrap();
    assert_eq!(
        store
            .page_summary(&authority.namespace)
            .await
            .unwrap()
            .admitted,
        1
    );
    assert_eq!(origin.recorder.hits("/pages/ok"), 1, "one admitted fetch");
    tokio::time::sleep(Duration::from_millis(700)).await;
    assert_eq!(receipts.count(&status1.capture_id), 1, "one WARC receipt");
    let (capture1, record1) = verify_receipt_row(&output, &receipt1).await;
    assert_eq!(
        capture1.effective_url,
        format!("https://upstream.test:{}/pages/ok", origin.addr.port())
    );
    assert!(String::from_utf8_lossy(&record1).contains("<html>/pages/ok hit 1</html>"));

    // 2. Same URL, later observation window → second capture.
    let later = page_job("/pages/ok", "2026-09-30T15:00:00Z");
    let key2 = authority.key(&later).unwrap();
    produce(&js, &authority.input_subject, vec![later]).await;
    until("second window receipt", Duration::from_secs(30), || {
        completed(key2.clone())
    })
    .await;
    let receipt2 = store
        .page_status(&key2)
        .await
        .unwrap()
        .unwrap()
        .receipt
        .unwrap();
    assert_ne!(receipt2.capture_id, receipt1.capture_id);
    assert_ne!(
        receipt2.payload_sha256, receipt1.payload_sha256,
        "a fresh observation of the page"
    );
    assert_eq!(origin.recorder.hits("/pages/ok"), 2);
    assert_eq!(
        store
            .page_summary(&authority.namespace)
            .await
            .unwrap()
            .admitted,
        2
    );
    verify_receipt_row(&output, &receipt2).await;

    // 3. Replay of a committed capture reference → same logical capture.
    let parquet_files = |prefix: String| {
        let output = output.clone();
        async move {
            output
                .list(Some(&ObjectPath::from(prefix)))
                .collect::<Vec<_>>()
                .await
                .len()
        }
    };
    let files_before = parquet_files(vnet_config.output_prefix.clone()).await;
    let mut headers = async_nats::HeaderMap::new();
    headers.insert("Nats-Msg-Id", "manual-replay-1");
    js.publish_with_headers(
        vnet_config.capture_subject.clone(),
        headers,
        serde_json::to_vec(&capture1).unwrap().into(),
    )
    .await
    .unwrap()
    .await
    .unwrap();
    until("replay acknowledged", Duration::from_secs(10), || {
        let js = js.clone();
        let name = vnet_config.consumer_name.clone();
        let subject = vnet_config.capture_subject.clone();
        async move {
            let stream = js
                .get_stream(js.stream_by_subject(&subject).await.unwrap())
                .await
                .unwrap();
            let mut consumer: jetstream::consumer::PullConsumer =
                stream.get_consumer(&name).await.unwrap();
            let info = consumer.info().await.unwrap();
            info.num_pending == 0 && info.num_ack_pending == 0
        }
    })
    .await;
    assert_eq!(
        parquet_files(vnet_config.output_prefix.clone()).await,
        files_before,
        "replay wrote no new batch"
    );
    assert_eq!(
        receipts.count(&capture1.capture_id),
        1,
        "replay re-emits the same receipt ID"
    );

    // 4. Same capture ID with different bytes → quarantined, index unchanged.
    let forged_body = b"<html>not what was fetched</html>";
    let mut forged = capture1.clone();
    forged.attempt_id = "forged-attempt".into();
    forged.body.key = format!("bodies/{}/forged-attempt.body", forged.capture_id);
    forged.body.size = forged_body.len() as u64;
    forged.body.sha256 = hex::encode(sha2::Sha256::digest(forged_body));
    staging
        .put(
            &ObjectPath::from(format!(
                "{}/{}",
                vnet_config.staging_prefix, forged.body.key
            )),
            forged_body.to_vec().into(),
        )
        .await
        .unwrap();
    let dlq_before = stream_messages(&js, &vnet_config.dead_letter_subject).await;
    js.publish(
        vnet_config.capture_subject.clone(),
        serde_json::to_vec(&forged).unwrap().into(),
    )
    .await
    .unwrap()
    .await
    .unwrap();
    until("conflict quarantined", Duration::from_secs(10), || {
        let js = js.clone();
        let subject = vnet_config.dead_letter_subject.clone();
        async move { stream_messages(&js, &subject).await == dlq_before + 1 }
    })
    .await;
    let index = vnet::index::CaptureIndex::new(output.clone(), &vnet_config.index_prefix);
    assert_eq!(
        index
            .get(&capture1.capture_id)
            .await
            .unwrap()
            .unwrap()
            .payload_sha256,
        receipt1.payload_sha256
    );

    // 5. Staged bytes that do not match their reference → quarantined.
    let mut corrupt = capture1.clone();
    corrupt.fetch_key = "0".repeat(64);
    corrupt.capture_id = vcapture::page::capture_id(&corrupt.fetch_key).unwrap();
    corrupt.job_id = format!("page-{}-0", corrupt.fetch_key);
    corrupt.body.key = format!("bodies/{}/tampered.body", corrupt.capture_id);
    staging
        .put(
            &ObjectPath::from(format!(
                "{}/{}",
                vnet_config.staging_prefix, corrupt.body.key
            )),
            b"tampered bytes".to_vec().into(),
        )
        .await
        .unwrap();
    js.publish(
        vnet_config.capture_subject.clone(),
        serde_json::to_vec(&corrupt).unwrap().into(),
    )
    .await
    .unwrap()
    .await
    .unwrap();
    until(
        "corrupt capture quarantined",
        Duration::from_secs(10),
        || {
            let js = js.clone();
            let subject = vnet_config.dead_letter_subject.clone();
            async move { stream_messages(&js, &subject).await == dlq_before + 2 }
        },
    )
    .await;
    assert!(index.get(&corrupt.capture_id).await.unwrap().is_none());

    // 6. Evidence store outage: staged by vproxy, but not complete until vnet
    //    commits. A page response alone is not success.
    output_down.store(true, Ordering::SeqCst);
    let outage = page_job("/pages/other", "outage");
    let key3 = authority.key(&outage).unwrap();
    produce(&js, &authority.input_subject, vec![outage]).await;
    until(
        "vproxy fetched during outage",
        Duration::from_secs(15),
        || async { origin.recorder.hits("/pages/other") == 1 },
    )
    .await;
    tokio::time::sleep(Duration::from_secs(3)).await;
    let during = store.page_status(&key3).await.unwrap().unwrap();
    assert!(
        during.published && !during.completed,
        "no completion without a committed WARC receipt"
    );
    output_down.store(false, Ordering::SeqCst);
    until(
        "receipt after evidence store recovers",
        Duration::from_secs(30),
        || completed(key3.clone()),
    )
    .await;
    assert_eq!(
        origin.recorder.hits("/pages/other"),
        1,
        "recovery did not refetch"
    );

    // 7. Receipt stream full after the index commit: redelivery resolves as a
    //    replay and the receipt is emitted once the broker accepts it.
    let held = stream_messages(&js, &authority.receipt_subject).await as i64;
    set_max_messages(&js, &authority.receipt_subject, held).await;
    let broker = page_job("/pages/ok?broker=1", "broker");
    let key4 = authority.key(&broker).unwrap();
    produce(&js, &authority.input_subject, vec![broker]).await;
    let capture4 = vcapture::page::capture_id(&key4).unwrap();
    until(
        "index committed while receipts blocked",
        Duration::from_secs(20),
        || {
            let index = index.clone();
            let id = capture4.clone();
            async move { index.get(&id).await.unwrap().is_some() }
        },
    )
    .await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert!(!store.page_status(&key4).await.unwrap().unwrap().completed);
    set_max_messages(&js, &authority.receipt_subject, -1).await;
    until(
        "receipt after broker recovers",
        Duration::from_secs(30),
        || completed(key4.clone()),
    )
    .await;

    // 8. vnet graceful shutdown flushes its pending batch before exiting.
    vnet_stop.notify_one();
    vnet_task.await.unwrap().unwrap();
    let late = page_job("/pages/ok?late=1", "late");
    let key5 = authority.key(&late).unwrap();
    produce(&js, &authority.input_subject, vec![late]).await;
    let capture5 = vcapture::page::capture_id(&key5).unwrap();
    until(
        "capture reference queued for vnet",
        Duration::from_secs(20),
        || {
            let staging = staging.clone();
            let key = format!("{}/manifests/{capture5}.json", vnet_config.staging_prefix);
            async move { staging.head(&ObjectPath::from(key)).await.is_ok() }
        },
    )
    .await;
    let restarted_stop = Arc::new(Notify::new());
    let restarted = start_vnet(restarted_stop.clone());
    until(
        "restarted vnet commits the backlog",
        Duration::from_secs(30),
        || completed(key5.clone()),
    )
    .await;
    restarted_stop.notify_one();
    restarted.await.unwrap().unwrap();

    let summary = store.page_summary(&authority.namespace).await.unwrap();
    println!(
        "summary: {summary:?}; backend: {}",
        if s3 { "minio" } else { "filesystem" }
    );
    assert_eq!(
        (summary.admitted, summary.completed, summary.failed),
        (5, 5, 0)
    );

    vproxy.shutdown().await;
    vdupe_task.abort();
    for subject in [
        &authority.input_subject,
        &authority.work_subject,
        &authority.failure_subject,
        &authority.dead_letter_subject,
        &vnet_config.capture_subject,
        &vnet_config.receipt_subject,
        &vnet_config.dead_letter_subject,
    ] {
        if let Ok(name) = js.stream_by_subject(subject).await {
            let _ = js.delete_stream(name).await;
        }
    }
    pool.close().await;
    admin
        .execute(format!("DROP SCHEMA {schema} CASCADE").as_str())
        .await
        .unwrap();
}
