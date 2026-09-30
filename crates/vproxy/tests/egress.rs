//! Opt-in vproxy integration tests against a real JetStream broker, a local
//! TLS origin and a filesystem staging store:
//!
//! VPROXY_TEST_NATS_URL=nats://127.0.0.1:4229 VPROXY_TEST_NATS_TOKEN=... \
//!   cargo test -p vproxy --test egress -- --ignored --nocapture
mod support;

use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    sync::{Arc, atomic::AtomicBool, atomic::Ordering},
    time::{Duration, Instant},
};
use support::*;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use vcapture::{capture::FailureCode, page::PageMethod};

const WAIT: Duration = Duration::from_secs(20);

struct TempDir(std::path::PathBuf);
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
fn tempdir(label: &str) -> TempDir {
    let path = std::env::temp_dir().join(format!("vproxy-{label}-{}", unique()));
    std::fs::create_dir_all(&path).unwrap();
    TempDir(path)
}

async fn raw_uds(path: &std::path::Path, request: &str) -> String {
    let mut stream = tokio::net::UnixStream::connect(path).await.unwrap();
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut response = Vec::new();
    let _ = tokio::time::timeout(Duration::from_secs(3), stream.read_to_end(&mut response)).await;
    String::from_utf8_lossy(&response).into_owned()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires VPROXY_TEST_NATS_URL and VPROXY_TEST_NATS_TOKEN"]
async fn egress_policy_capture_and_dependency_failures() {
    let logs = install_logs();
    let (nats_url, nats_token) = nats_env().expect("VPROXY_TEST_NATS_URL/TOKEN");
    let suffix = unique();
    let names = Names::new(&suffix);
    let dir = tempdir("egress");
    let origin = upstream::start(&[upstream::HOST, "cdn.upstream.test"]).await;
    let loaded = config(
        &dir.0,
        &names,
        &nats_url,
        &nats_token,
        origin.addr.port(),
        &origin.ca_pem,
        &Settings::default(),
    );
    let js = vproxy_js(&nats_url, &nats_token).await;
    create_streams(&js, &names, &suffix).await;
    let collector = Collector::start(&js, &names).await;

    let fail_storage = Arc::new(AtomicBool::new(false));
    let staging = vproxy::staging::open_store(&loaded.config.staging.url).unwrap();
    let deps = vproxy::Dependencies {
        staging_store: Arc::new(FlakyStore {
            inner: staging,
            fail: fail_storage.clone(),
        }),
        resolver: Arc::new(TableResolver(HashMap::from([(
            "rebind.upstream.test".to_owned(),
            vec!["10.0.0.7".parse().unwrap()],
        )]))),
    };
    let uds = loaded.config.listen.uds_path.clone();
    let running = start(loaded, deps);
    tokio::time::sleep(Duration::from_millis(500)).await;
    let ns = names.namespace.clone();
    let run = |target: &str, path: &str, window: &str, policy: &str| {
        work(&ns, target, PageMethod::Get, path, window, policy)
    };
    let port = origin.addr.port();
    let base = format!("https://upstream.test:{port}");

    // --- Not an open proxy -------------------------------------------------
    use std::os::unix::fs::PermissionsExt;
    assert_eq!(
        std::fs::metadata(&uds).unwrap().permissions().mode() & 0o777,
        0o600
    );
    let before = origin.recorder.requests.load(Ordering::Relaxed);
    for request in [
        "GET / HTTP/1.1\r\nHost: upstream.test\r\nConnection: close\r\n\r\n".to_owned(),
        "GET / HTTP/1.1\r\nHost: x\r\nx-vproxy-ticket: forged\r\nConnection: close\r\n\r\n"
            .to_owned(),
        format!("GET {base}/pages/ok HTTP/1.1\r\nHost: upstream.test\r\nConnection: close\r\n\r\n"),
        "CONNECT upstream.test:443 HTTP/1.1\r\nHost: upstream.test:443\r\n\r\n".to_owned(),
    ] {
        let response = raw_uds(&uds, &request).await;
        // 403 (no/forged ticket) or Pingora's own 405 for CONNECT: never a tunnel.
        assert!(
            response.starts_with("HTTP/1.1 4") || response.is_empty(),
            "{response}"
        );
    }
    assert_eq!(
        origin.recorder.requests.load(Ordering::Relaxed),
        before,
        "no upstream request without a ticket"
    );

    // --- Basic capture + stored-result reuse --------------------------------
    let ok = run("docs", "/pages/ok", "w1", "html");
    submit(&js, &names.work, &ok, &ok.job_id).await;
    let capture = collector.capture(&ok.capture_id, WAIT).await;
    capture.validate().unwrap();
    assert_eq!(capture.status, 200);
    assert_eq!(capture.effective_url, format!("{base}/pages/ok"));
    assert_eq!(capture.remote_ip.as_deref(), Some("127.0.0.1"));
    let body = read_body(&dir.0, &capture);
    assert_eq!(body, b"<html>/pages/ok hit 1</html>");
    assert_eq!(capture.body.sha256, hex::encode(Sha256::digest(&body)));
    let sent = origin.recorder.last_headers("/pages/ok");
    assert!(
        sent.iter()
            .any(|(n, v)| n == "user-agent" && v.starts_with("ValleResearch/1.0"))
    );
    assert!(
        sent.iter().all(|(n, _)| !n.starts_with("x-vproxy")),
        "internal routing headers stripped"
    );
    assert!(
        sent.iter()
            .any(|(n, v)| n == "host" && v == &format!("upstream.test:{port}"))
    );
    // Redelivery of the same admitted job (e.g. after a crash before ACK)
    // reuses the committed manifest: no second upstream fetch.
    submit(&js, &names.work, &ok, "redelivery-of-ok").await;
    wait_for(|| {
        running
            .handles
            .shared
            .limits
            .counters
            .captures_reused
            .load(Ordering::Relaxed)
            >= 1
    })
    .await;
    assert_eq!(origin.recorder.hits("/pages/ok"), 1);
    assert_eq!(staged_files(&dir.0, &ok.capture_id).len(), 1);

    // --- Redirects: allowed, then every denial ------------------------------
    let redirect = run("docs", "/pages/redirect-ok", "w1", "html");
    submit(&js, &names.work, &redirect, &redirect.job_id).await;
    let capture = collector.capture(&redirect.capture_id, WAIT).await;
    assert_eq!(
        capture.effective_url,
        format!("{base}/pages/ok?via=redirect")
    );
    assert_eq!(capture.redirects.len(), 1);
    assert_eq!(capture.redirects[0].status, 302);

    let cdn = run("docs", "/pages/redirect-cdn", "w1", "html");
    submit(&js, &names.work, &cdn, &cdn.job_id).await;
    let capture = collector.capture(&cdn.capture_id, WAIT).await;
    assert_eq!(
        capture.effective_url,
        format!("https://cdn.upstream.test:{port}/pages/other")
    );
    assert!(
        origin
            .recorder
            .last_headers("/pages/redirect-cdn")
            .iter()
            .any(|(n, _)| n == "authorization")
    );
    assert!(
        origin
            .recorder
            .last_headers("/pages/other")
            .iter()
            .all(|(n, _)| n != "authorization"),
        "credentials never follow a redirect to another host"
    );

    for (path, code) in [
        ("/pages/redirect-evil", FailureCode::RedirectDenied),
        ("/pages/redirect-downgrade", FailureCode::RedirectDenied),
        ("/pages/redirect-metadata", FailureCode::RedirectDenied),
        ("/pages/redirect-outside", FailureCode::RedirectDenied),
        ("/pages/redirect-rebind", FailureCode::DestinationDenied),
        ("/pages/loop", FailureCode::TooManyRedirects),
    ] {
        let job = run("docs", path, "w1", "html");
        submit(&js, &names.work, &job, &job.job_id).await;
        let failure = collector.failure(&job.capture_id, WAIT).await;
        assert_eq!(failure.code, code, "{path}: {}", failure.detail);
        assert!(!manifest_exists(&dir.0, &job.capture_id));
    }

    // --- SSRF / destination and TLS ------------------------------------------
    let connections = origin.recorder.connections.load(Ordering::Relaxed);
    let ssrf = run("ssrf", "/pages/ok", "w1", "html");
    submit(&js, &names.work, &ssrf, &ssrf.job_id).await;
    assert_eq!(
        collector.failure(&ssrf.capture_id, WAIT).await.code,
        FailureCode::DestinationDenied
    );
    assert_eq!(
        origin.recorder.connections.load(Ordering::Relaxed),
        connections,
        "loopback never dialled"
    );
    let wrong = run("wrongcert", "/pages/ok", "w1", "html");
    submit(&js, &names.work, &wrong, &wrong.job_id).await;
    let failure = collector.failure(&wrong.capture_id, WAIT).await;
    assert_eq!(
        failure.code,
        FailureCode::DestinationDenied,
        "{}",
        failure.detail
    );
    assert!(
        failure.detail.contains("TLS certificate"),
        "{}",
        failure.detail
    );
    assert_eq!(
        origin.recorder.hits("/pages/ok"),
        2,
        "direct fetch + redirect only; mismatched TLS never sent a request"
    );
    for (job, code) in [
        (run("docs", "/admin", "w1", "html"), FailureCode::PathDenied),
        (
            run("nowhere", "/pages/ok", "w1", "html"),
            FailureCode::UnknownTarget,
        ),
        (
            run("docs", "/pages/ok", "w1", "no-such-policy"),
            FailureCode::UnknownCapturePolicy,
        ),
        (
            {
                let mut job = run("docs", "/pages/ok", "template", "html");
                job.job.instruction.revision = 9;
                job
            },
            FailureCode::UnsupportedInstruction,
        ),
    ] {
        submit(&js, &names.work, &job, &job.job_id).await;
        assert_eq!(collector.failure(&job.capture_id, WAIT).await.code, code);
    }

    // --- Secret redaction ------------------------------------------------------
    let echo = run("docs", "/pages/echo", "w1", "html");
    submit(&js, &names.work, &echo, &echo.job_id).await;
    let capture = collector.capture(&echo.capture_id, WAIT).await;
    let received = origin.recorder.last_headers("/pages/echo");
    assert!(
        received
            .iter()
            .any(|(n, v)| n == "authorization" && v == &format!("Bearer {SECRET}"))
    );
    let json = serde_json::to_string(&capture).unwrap();
    assert!(
        !json.contains(SECRET),
        "capture metadata must not contain the credential"
    );
    assert!(capture.redacted_headers.contains(&"x-echo-auth".to_owned()));
    assert!(
        capture
            .redacted_headers
            .contains(&"x-echo-token".to_owned()),
        "bare token echo redacted"
    );
    assert!(capture.redacted_headers.contains(&"set-cookie".to_owned()));
    assert!(
        !std::fs::read_to_string(
            dir.0
                .join(format!("staging/vproxy/manifests/{}.json", echo.capture_id))
        )
        .unwrap()
        .contains(SECRET)
    );

    // --- Size limits --------------------------------------------------------------
    for path in ["/pages/big", "/pages/big-chunked"] {
        let job = run("docs", path, "w1", "html");
        submit(&js, &names.work, &job, &job.job_id).await;
        let failure = collector.failure(&job.capture_id, WAIT).await;
        assert_eq!(failure.code, FailureCode::ResponseTooLarge, "{path}");
        assert!(
            staged_files(&dir.0, &job.capture_id).is_empty(),
            "{path}: nothing staged"
        );
    }

    // --- Timeouts, truncation, 5xx: bounded retries, never a capture ------------
    for (target, path, codes) in [
        (
            "slow",
            "/pages/slow-header",
            &[FailureCode::RetriesExhausted][..],
        ),
        ("slow", "/pages/stall", &[FailureCode::Truncated][..]),
        ("docs", "/pages/truncated", &[FailureCode::Truncated][..]),
        ("docs", "/pages/error", &[FailureCode::RetriesExhausted][..]),
    ] {
        let started = Instant::now();
        let job = run(target, path, "w1", "fail-fast");
        submit(&js, &names.work, &job, &job.job_id).await;
        let failure = collector
            .failure(&job.capture_id, Duration::from_secs(40))
            .await;
        assert!(
            codes.contains(&failure.code),
            "{path}: {:?} {}",
            failure.code,
            failure.detail
        );
        assert_eq!(
            origin.recorder.hits(path),
            2,
            "{path}: exactly max_attempts upstream tries"
        );
        assert!(!manifest_exists(&dir.0, &job.capture_id));
        println!("{path}: {:?} after {:?}", failure.code, started.elapsed());
    }

    // --- 429 with Retry-After is honoured, then captured ------------------------
    let started = Instant::now();
    let throttle = run("docs", "/pages/throttle", "w1", "html");
    submit(&js, &names.work, &throttle, &throttle.job_id).await;
    let capture = collector
        .capture(&throttle.capture_id, Duration::from_secs(30))
        .await;
    assert_eq!(read_body(&dir.0, &capture), b"<html>finally</html>");
    assert!(
        started.elapsed() >= Duration::from_secs(2),
        "two 1s Retry-After waits"
    );
    assert_eq!(origin.recorder.hits("/pages/throttle"), 3);

    // --- Representation fidelity -------------------------------------------------
    let job = run("docs", "/pages/image", "w1", "html");
    submit(&js, &names.work, &job, &job.job_id).await;
    assert_eq!(
        collector.failure(&job.capture_id, WAIT).await.code,
        FailureCode::ContentTypeDenied
    );
    let missing = run("docs", "/pages/missing", "w1", "html");
    submit(&js, &names.work, &missing, &missing.job_id).await;
    assert_eq!(
        collector.capture(&missing.capture_id, WAIT).await.status,
        404
    );
    let gzip = run("docs", "/pages/gzip", "w1", "html");
    submit(&js, &names.work, &gzip, &gzip.job_id).await;
    let capture = collector.capture(&gzip.capture_id, WAIT).await;
    assert_eq!(capture.content_encoding.as_deref(), Some("gzip"));
    assert_eq!(
        &read_body(&dir.0, &capture)[..2],
        &[0x1f, 0x8b],
        "content coding preserved"
    );
    let chunked = run("docs", "/pages/chunked", "w1", "html");
    submit(&js, &names.work, &chunked, &chunked.job_id).await;
    let capture = collector.capture(&chunked.capture_id, WAIT).await;
    assert_eq!(read_body(&dir.0, &capture), b"hello world");
    assert!(
        capture
            .response_headers
            .iter()
            .all(|h| h.0 != "transfer-encoding")
    );
    let head = work(&ns, "docs", PageMethod::Head, "/pages/head", "w1", "html");
    submit(&js, &names.work, &head, &head.job_id).await;
    let capture = collector.capture(&head.capture_id, WAIT).await;
    assert_eq!(capture.body.size, 0);
    assert!(
        capture
            .response_headers
            .iter()
            .any(|h| h.0 == "content-length" && h.1 == "1234")
    );

    // --- Connection reuse ------------------------------------------------------
    let connections = origin.recorder.connections.load(Ordering::Relaxed);
    for n in 0..20 {
        let job = run("docs", &format!("/pages/ok?reuse={n}"), "w1", "html");
        submit(&js, &names.work, &job, &job.job_id).await;
        collector.capture(&job.capture_id, WAIT).await;
    }
    let opened = origin.recorder.connections.load(Ordering::Relaxed) - connections;
    assert!(
        opened <= 3,
        "20 sequential fetches opened {opened} upstream connections"
    );

    // --- Storage outage: backpressure, then recovery ----------------------------
    fail_storage.store(true, Ordering::SeqCst);
    let stored = run("docs", "/pages/ok?storage=1", "w1", "html");
    submit(&js, &names.work, &stored, &stored.job_id).await;
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert!(
        collector.find(&stored.capture_id).is_none(),
        "no capture while storage is down"
    );
    assert!(
        !running.handles.health.ready(),
        "readiness reflects the storage pause"
    );
    fail_storage.store(false, Ordering::SeqCst);
    collector.capture(&stored.capture_id, WAIT).await;

    // --- Broker outage: capture stream full → no ACK, republish from manifest ---
    let capture_stream_name = js.stream_by_subject(&names.capture).await.unwrap();
    let mut capture_stream = js.get_stream(&capture_stream_name).await.unwrap();
    let mut stream_config = capture_stream.info().await.unwrap().config.clone();
    let held = capture_stream.info().await.unwrap().state.messages as i64;
    stream_config.max_messages = held;
    js.update_stream(stream_config.clone()).await.unwrap();
    let brokered = run("docs", "/pages/ok?broker=1", "w1", "html");
    submit(&js, &names.work, &brokered, &brokered.job_id).await;
    wait_for(|| manifest_exists(&dir.0, &brokered.capture_id)).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(
        collector.find(&brokered.capture_id).is_none(),
        "full stream accepted nothing"
    );
    assert!(
        running.handles.health.paused().is_some(),
        "broker failure pauses intake"
    );
    stream_config.max_messages = -1;
    js.update_stream(stream_config).await.unwrap();
    let capture = collector
        .capture(&brokered.capture_id, Duration::from_secs(30))
        .await;
    assert_eq!(
        staged_files(&dir.0, &brokered.capture_id).len(),
        1,
        "republished, not refetched"
    );
    assert_eq!(
        capture.attempt_id,
        serde_json::from_slice::<vcapture::capture::CaptureRef>(
            &std::fs::read(dir.0.join(format!(
                "staging/vproxy/manifests/{}.json",
                brokered.capture_id
            )))
            .unwrap()
        )
        .unwrap()
        .attempt_id
    );

    // --- Logs never contain the credential ---------------------------------------
    let log_text = String::from_utf8_lossy(&logs.0.lock().unwrap()).into_owned();
    assert!(log_text.contains("capture staged"), "log capture is wired");
    assert!(
        log_text.contains("pingora_proxy"),
        "Pingora's log records reach the sink"
    );
    assert!(!log_text.contains(SECRET), "secret leaked into logs");
    assert!(
        !log_text.contains(&nats_token),
        "broker token leaked into logs"
    );

    let elapsed = running.shutdown().await;
    println!("graceful shutdown took {elapsed:?}");
    delete_streams(&js, &names).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires VPROXY_TEST_NATS_URL and VPROXY_TEST_NATS_TOKEN"]
async fn graceful_shutdown_drains_then_interrupted_capture_resumes_once() {
    let (nats_url, nats_token) = nats_env().expect("VPROXY_TEST_NATS_URL/TOKEN");
    let suffix = unique();
    let names = Names::new(&suffix);
    let dir = tempdir("shutdown");
    let origin = upstream::start(&[upstream::HOST]).await;
    let js = vproxy_js(&nats_url, &nats_token).await;
    create_streams(&js, &names, &suffix).await;
    let collector = Collector::start(&js, &names).await;
    let make = |drain| {
        let loaded = config(
            &dir.0,
            &names,
            &nats_url,
            &nats_token,
            origin.addr.port(),
            &origin.ca_pem,
            &Settings {
                drain_seconds: drain,
                ..Default::default()
            },
        );
        let deps = vproxy::Dependencies::production(&loaded).unwrap();
        start(loaded, deps)
    };

    // 1. SIGTERM-equivalent while a 2s capture streams: it finishes and ACKs.
    let running = make(4);
    tokio::time::sleep(Duration::from_millis(500)).await;
    let slow = work(
        &names.namespace,
        "docs",
        PageMethod::Get,
        "/pages/slow-body",
        "drain",
        "html",
    );
    submit(&js, &names.work, &slow, &slow.job_id).await;
    wait_for(|| origin.recorder.hits("/pages/slow-body") == 1).await;
    let elapsed = running.shutdown().await;
    let capture = collector
        .capture(&slow.capture_id, Duration::from_secs(1))
        .await;
    assert_eq!(capture.body.size, 40);
    println!("drained in-flight capture; shutdown took {elapsed:?}");

    // 2. Drain window too short: the capture is cancelled, nothing committed,
    //    and the job is NAKed for redelivery.
    let running = make(1);
    tokio::time::sleep(Duration::from_millis(500)).await;
    let cut = work(
        &names.namespace,
        "docs",
        PageMethod::Get,
        "/pages/slow-body",
        "cut",
        "html",
    );
    submit(&js, &names.work, &cut, &cut.job_id).await;
    wait_for(|| origin.recorder.hits("/pages/slow-body") == 2).await;
    running.shutdown().await;
    assert!(collector.find(&cut.capture_id).is_none());
    assert!(
        !manifest_exists(&dir.0, &cut.capture_id),
        "interrupted capture left no manifest"
    );

    // 3. A new instance picks the redelivered job up and captures it once.
    let running = make(3);
    let capture = collector
        .capture(&cut.capture_id, Duration::from_secs(30))
        .await;
    assert_eq!(capture.body.size, 40);
    assert_eq!(
        staged_files(&dir.0, &cut.capture_id).len(),
        1,
        "one staged body, no orphans"
    );
    assert_eq!(
        collector
            .captures
            .lock()
            .unwrap()
            .iter()
            .filter(|c| c.capture_id == cut.capture_id)
            .count(),
        1
    );
    running.shutdown().await;
    delete_streams(&js, &names).await;
}

async fn vproxy_js(url: &str, token: &str) -> async_nats::jetstream::Context {
    let client = async_nats::ConnectOptions::new()
        .token(token.to_owned())
        .connect(url)
        .await
        .unwrap();
    async_nats::jetstream::new(client)
}

async fn wait_for(mut check: impl FnMut() -> bool) {
    let deadline = Instant::now() + WAIT;
    while !check() {
        assert!(Instant::now() < deadline, "condition not reached");
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}
