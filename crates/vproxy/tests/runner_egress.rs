//! Runner-facing egress: authenticated CONNECT over a TLS listener to one
//! target (TLS end to end with the origin), and the runner capture handoff
//! through vproxy staging into a vnet WARC record.
mod support;

use async_nats::jetstream;
use async_trait::async_trait;
use futures_util::StreamExt;
use object_store::{ObjectStore, ObjectStoreExt, path::Path as ObjectPath};
use pingora::server::{Server, configuration::ServerConf};
use sha2::Digest;
use std::{
    collections::HashMap,
    net::IpAddr,
    sync::{Arc, Mutex, atomic::Ordering},
    time::{Duration, Instant},
};
use support::{Names, Settings, TableResolver, upstream};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    net::TcpStream,
    sync::Notify,
};
use tokio_rustls::{TlsConnector, client::TlsStream};
use vcapture::capture::{CaptureReceipt, CaptureRef, HeaderField};
use vproxy::runner_egress::{
    CAPTURES_PATH, PROVENANCE_HEADER, RunnerSubmission, SUBMISSION_SCHEMA_VERSION,
};

const TOKEN: &str = "runner-egress-test-token-0123456789";
const PROXY_NAME: &str = "vproxy.test";

struct Trigger(Arc<Notify>);

#[async_trait]
impl pingora::server::ShutdownSignalWatch for Trigger {
    async fn recv(&self) -> pingora::server::ShutdownSignal {
        self.0.notified().await;
        pingora::server::ShutdownSignal::FastShutdown
    }
}

/// Throwaway CA + `vproxy.test` leaf for the runner listener.
struct ProxyTls {
    ca: rustls::pki_types::CertificateDer<'static>,
    ca_pem: String,
    cert_file: std::path::PathBuf,
    key_file: std::path::PathBuf,
}

fn proxy_tls(dir: &std::path::Path) -> ProxyTls {
    use rcgen::{BasicConstraints, CertificateParams, DnType, IsCa, Issuer, KeyPair};
    let ca_key = KeyPair::generate().unwrap();
    let mut ca_params = CertificateParams::new(Vec::<String>::new()).unwrap();
    ca_params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    // Distinct subjects: OpenSSL (Node) treats a leaf whose subject equals its
    // issuer as self-signed, which rustls does not.
    ca_params.distinguished_name.push(DnType::CommonName, "vproxy runner test CA");
    let ca = ca_params.self_signed(&ca_key).unwrap();
    let issuer = Issuer::new(ca_params, ca_key);
    let key = KeyPair::generate().unwrap();
    let mut leaf_params =
        CertificateParams::new(vec![PROXY_NAME.to_string(), "127.0.0.1".to_string()]).unwrap();
    leaf_params.distinguished_name.push(DnType::CommonName, PROXY_NAME);
    let leaf = leaf_params.signed_by(&key, &issuer).unwrap();
    let cert_file = dir.join("proxy.crt");
    let key_file = support::private_file(dir, "proxy.key", &key.serialize_pem());
    std::fs::write(&cert_file, leaf.pem()).unwrap();
    ProxyTls {
        ca: ca.der().clone(),
        ca_pem: ca.pem(),
        cert_file,
        key_file,
    }
}

fn connector(roots: &[rustls::pki_types::CertificateDer<'static>]) -> TlsConnector {
    let mut store = rustls::RootCertStore::empty();
    for root in roots {
        store.add(root.clone()).unwrap();
    }
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let config = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_root_certificates(store)
        .with_no_client_auth();
    TlsConnector::from(Arc::new(config))
}

fn pem_certs(pem: &str) -> Vec<rustls::pki_types::CertificateDer<'static>> {
    use rustls::pki_types::{CertificateDer, pem::PemObject};
    CertificateDer::pem_slice_iter(pem.as_bytes())
        .map(|c| c.unwrap())
        .collect()
}

/// The runner side of the listener: TLS to vproxy, verified as `vproxy.test`.
struct Runner {
    addr: String,
    proxy: TlsConnector,
    origin: TlsConnector,
}

impl Runner {
    async fn dial(&self) -> TlsStream<TcpStream> {
        let tcp = TcpStream::connect(&self.addr).await.unwrap();
        let name = rustls::pki_types::ServerName::try_from(PROXY_NAME).unwrap();
        self.proxy.connect(name, tcp).await.unwrap()
    }

    async fn request(&self, raw: &[u8]) -> (String, TlsStream<TcpStream>) {
        let mut stream = self.dial().await;
        stream.write_all(raw).await.unwrap();
        let head = read_head(&mut stream).await;
        (head, stream)
    }

    /// CONNECT then TLS to the origin inside the tunnel (TLS in TLS).
    async fn tunnel(&self, authority: &str) -> TlsStream<TlsStream<TcpStream>> {
        let (head, stream) = self
            .request(connect(authority, Some(&format!("Bearer {TOKEN}"))).as_bytes())
            .await;
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        let name = rustls::pki_types::ServerName::try_from(upstream::HOST).unwrap();
        self.origin.connect(name, stream).await.unwrap()
    }

    async fn submit(&self, submission: &RunnerSubmission, body: &[u8]) -> (u16, Vec<u8>) {
        use base64::Engine;
        let provenance = base64::engine::general_purpose::STANDARD
            .encode(serde_json::to_vec(submission).unwrap());
        let mut raw = format!(
            "POST {CAPTURES_PATH} HTTP/1.1\r\nhost: {PROXY_NAME}\r\nauthorization: Bearer {TOKEN}\r\n{PROVENANCE_HEADER}: {provenance}\r\ncontent-length: {}\r\n\r\n",
            body.len()
        )
        .into_bytes();
        raw.extend_from_slice(body);
        let (head, mut stream) = self.request(&raw).await;
        let mut rest = Vec::new();
        let _ = stream.read_to_end(&mut rest).await;
        (head[9..12].parse().unwrap(), rest)
    }
}

async fn read_head<S: AsyncRead + Unpin>(stream: &mut S) -> String {
    let mut head = Vec::new();
    let mut byte = [0u8; 1];
    while !head.ends_with(b"\r\n\r\n") {
        let n = tokio::time::timeout(Duration::from_secs(5), stream.read(&mut byte))
            .await
            .unwrap()
            .unwrap();
        assert!(n == 1, "closed before a complete head");
        head.push(byte[0]);
    }
    String::from_utf8(head).unwrap()
}

fn connect(authority: &str, auth: Option<&str>) -> String {
    let auth = auth
        .map(|a| format!("proxy-authorization: {a}\r\n"))
        .unwrap_or_default();
    format!("CONNECT {authority} HTTP/1.1\r\nhost: {authority}\r\n{auth}\r\n")
}

/// One GET inside a tunnel; returns status, headers (lowercase) and the exact body.
async fn get<S: AsyncRead + AsyncWrite + Unpin>(
    tls: &mut S,
    path: &str,
) -> (u16, Vec<(String, String)>, Vec<u8>) {
    tls.write_all(
        format!("GET {path} HTTP/1.1\r\nhost: {}\r\nconnection: close\r\n\r\n", upstream::HOST)
            .as_bytes(),
    )
    .await
    .unwrap();
    let head = read_head(tls).await;
    let mut lines = head.trim_end().split("\r\n");
    let status = lines.next().unwrap()[9..12].parse().unwrap();
    let headers: Vec<(String, String)> = lines
        .filter_map(|l| l.split_once(':'))
        .map(|(n, v)| (n.trim().to_ascii_lowercase(), v.trim().to_owned()))
        .collect();
    let length: usize = headers
        .iter()
        .find(|(n, _)| n == "content-length")
        .map(|(_, v)| v.parse().unwrap())
        .unwrap();
    let mut body = vec![0u8; length];
    tls.read_exact(&mut body).await.unwrap();
    (status, headers, body)
}

fn runner_settings(listen_addr: &str, dir: &std::path::Path, tls: &ProxyTls, policy: &str) -> vproxy::config::RunnerEgressConfig {
    serde_json::from_value(serde_json::json!({
        "listen_addr": listen_addr,
        "token_file": support::private_file(dir, "runner.token", TOKEN),
        "target": "docs",
        "tls": {"cert_file": tls.cert_file, "key_file": tls.key_file},
        "capture_policy": policy,
        "user_agent_profile": "research",
        "template": {"id": "fetch-page", "revision": 1},
    }))
    .unwrap()
}

fn free_addr() -> String {
    let probe = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    probe.local_addr().unwrap().to_string()
}

async fn wait_listening(addr: &str) {
    for _ in 0..100 {
        if TcpStream::connect(addr).await.is_ok() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("listener {addr} did not start");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn runner_tunnel_reaches_only_the_configured_target() {
    let upstream = upstream::start(&[upstream::HOST, "cdn.upstream.test"]).await;
    let port = upstream.addr.port();
    let dir = std::env::temp_dir().join(format!("vproxy-runner-egress-{}", support::unique()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut loaded = support::config(
        &dir,
        &Names::new(&support::unique()),
        "nats://127.0.0.1:1",
        "unused-nats-token",
        port,
        &upstream.ca_pem,
        &Settings::default(),
    );
    let tls = proxy_tls(&dir);
    let listen_addr = free_addr();
    let settings = runner_settings(&listen_addr, &dir, &tls, "html");
    loaded.config.listen.runner_egress = Some(settings.clone());
    // test_resolve pins upstream.test/cdn.upstream.test to 127.0.0.1 (allowed
    // for "docs"); rebind.upstream.test is a redirect host that resolves to a
    // forbidden private address.
    let resolver = Arc::new(TableResolver(HashMap::from([(
        "rebind.upstream.test".to_string(),
        vec!["10.0.0.5".parse::<IpAddr>().unwrap()],
    )])));
    let deps = vproxy::Dependencies {
        staging_store: vproxy::staging::open_store(&loaded.config.staging.url).unwrap(),
        resolver,
    };
    let shared = vproxy::shared(loaded, deps);
    let (service, counters) = vproxy::runner_egress_service(shared, &settings).unwrap();

    let stop = Arc::new(Notify::new());
    let trigger = Trigger(stop.clone());
    let thread = std::thread::spawn(move || {
        let conf = ServerConf {
            threads: 1,
            grace_period_seconds: Some(0),
            graceful_shutdown_timeout_seconds: Some(1),
            ..Default::default()
        };
        let mut server = Server::new_with_opt_and_conf(None, conf);
        server.bootstrap();
        server.add_service(service);
        server.run(pingora::server::RunArgs {
            shutdown_signal: Box::new(trigger),
        });
    });
    wait_listening(&listen_addr).await;
    let runner = Runner {
        addr: listen_addr.clone(),
        proxy: connector(&[tls.ca.clone()]),
        origin: connector(&pem_certs(&upstream.ca_pem)),
    };

    let allowed = format!("{}:{port}", upstream::HOST);
    let basic = {
        use base64::Engine;
        base64::engine::general_purpose::STANDARD.encode(format!("runner:{TOKEN}"))
    };
    let origin_connections = || upstream.recorder.connections.load(Ordering::Relaxed);

    // The listener is TLS: a plaintext client gets no proxy service.
    {
        let mut plain = TcpStream::connect(&listen_addr).await.unwrap();
        plain.write_all(connect(&allowed, Some(&format!("Bearer {TOKEN}"))).as_bytes()).await.unwrap();
        let mut buf = [0u8; 64];
        let n = tokio::time::timeout(Duration::from_secs(5), plain.read(&mut buf)).await.unwrap().unwrap_or(0);
        assert!(!buf[..n].starts_with(b"HTTP/1.1 200"), "plaintext CONNECT was served");
    }

    // Not a forward proxy: plain requests are refused.
    let (head, _) = runner
        .request(format!("GET http://{allowed}/pages/ok HTTP/1.1\r\nhost: {allowed}\r\n\r\n").as_bytes())
        .await;
    assert!(head.starts_with("HTTP/1.1 405"), "{head}");

    // No credential, or a wrong one: 407 with a Basic challenge (Chromium
    // only sends proxy credentials after a challenge).
    let (head, _) = runner.request(connect(&allowed, None).as_bytes()).await;
    assert!(head.starts_with("HTTP/1.1 407"), "{head}");
    assert!(head.contains("proxy-authenticate: Basic"), "{head}");
    let (head, _) = runner
        .request(connect(&allowed, Some("Bearer runner-egress-test-token-WRONG")).as_bytes())
        .await;
    assert!(head.starts_with("HTTP/1.1 407"), "{head}");

    // Out-of-policy destinations: foreign host, wrong port, IP literal, and an
    // allowed redirect host that resolves to a forbidden address.
    let before_denials = origin_connections();
    let bearer = format!("Bearer {TOKEN}");
    for authority in [
        format!("evil.example:{port}"),
        format!("{}:443", upstream::HOST),
        format!("127.0.0.1:{port}"),
        format!("rebind.upstream.test:{port}"),
    ] {
        let (head, _) = runner.request(connect(&authority, Some(&bearer)).as_bytes()).await;
        assert!(head.starts_with("HTTP/1.1 403"), "{authority}: {head}");
    }
    assert_eq!(origin_connections(), before_denials, "a denied CONNECT reached the origin");

    // Allowed: tunnel through Pingora, then TLS end to end with the origin.
    // The runner verifies the origin's certificate against the origin's CA;
    // vproxy holds no key for upstream.test, so a successful handshake proves
    // it did not terminate TLS.
    let mut tls_origin = runner.tunnel(&allowed).await;
    let (status, _, body) = get(&mut tls_origin, "/pages/ok").await;
    assert_eq!(status, 200);
    assert!(String::from_utf8_lossy(&body).contains("hit 1"));
    assert_eq!(upstream.recorder.hits("/pages/ok"), 1);
    drop(tls_origin);

    // The Basic form (what Chromium sends) is accepted too.
    let (head, _) = runner
        .request(connect(&allowed, Some(&format!("Basic {basic}"))).as_bytes())
        .await;
    assert!(head.starts_with("HTTP/1.1 200"), "{head}");

    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(counters.opened.load(Ordering::Relaxed), 2);
    assert_eq!(counters.unauthenticated.load(Ordering::Relaxed), 2);
    assert_eq!(counters.denied.load(Ordering::Relaxed), 5); // 405 + four 403s
    assert!(counters.bytes_from_origin.load(Ordering::Relaxed) > 0);

    stop.notify_one();
    tokio::task::spawn_blocking(move || thread.join().unwrap())
        .await
        .unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}

#[derive(Clone, Default)]
struct Receipts(Arc<Mutex<Vec<CaptureReceipt>>>);

impl Receipts {
    fn find(&self, capture_id: &str) -> Vec<CaptureReceipt> {
        self.0.lock().unwrap().iter().filter(|r| r.capture_id == capture_id).cloned().collect()
    }
}

async fn watch_receipts(js: &jetstream::Context, subject: &str) -> Receipts {
    let receipts = Receipts::default();
    let stream = js.get_stream(js.stream_by_subject(subject).await.unwrap()).await.unwrap();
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
            sink.0.lock().unwrap().push(serde_json::from_slice(&message.payload).unwrap());
        }
    });
    receipts
}

/// Reads the receipt's Parquet row, re-validates the WARC record with vnet's
/// own checker, and returns the archived CaptureRef and the record bytes.
async fn archived(output: &Arc<dyn ObjectStore>, receipt: &CaptureReceipt) -> (CaptureRef, Vec<u8>) {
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
        let refs = column("capture_ref");
        let capture: CaptureRef =
            serde_json::from_str(refs.as_any().downcast_ref::<StringArray>().unwrap().value(row)).unwrap();
        let records = column("warc_record");
        let record = records.as_any().downcast_ref::<BinaryArray>().unwrap().value(row).to_vec();
        vnet::warc_record::validate_record(&record, &capture, &receipt.warc_record_id).unwrap();
        return (capture, record);
    }
    panic!("receipt row not found");
}

/// The HTTP payload inside a WARC response record: after the WARC header
/// block and the HTTP header block, minus the record's trailing CRLF CRLF.
fn warc_payload(record: &[u8]) -> &[u8] {
    let split = |bytes: &[u8]| bytes.windows(4).position(|w| w == b"\r\n\r\n").unwrap() + 4;
    let block = &record[split(record)..];
    let payload = &block[split(block)..];
    payload.strip_suffix(b"\r\n\r\n").unwrap()
}

fn warc_header<'a>(record: &'a [u8], name: &str) -> Option<&'a str> {
    let end = record.windows(4).position(|w| w == b"\r\n\r\n")?;
    std::str::from_utf8(&record[..end])
        .ok()?
        .split("\r\n")
        .find_map(|l| l.split_once(": ").filter(|(n, _)| n.eq_ignore_ascii_case(name)).map(|(_, v)| v))
}

/// Runner tunnel → origin PDF → `POST /v1/captures` → vproxy staging +
/// manifest → CaptureRef → vnet WARC + CaptureReceipt. Needs JetStream:
/// `VPROXY_TEST_NATS_URL` / `VPROXY_TEST_NATS_TOKEN`.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs NATS JetStream (VPROXY_TEST_NATS_URL)"]
async fn runner_capture_is_archived_byte_for_byte() {
    let (nats_url, nats_token) = support::nats_env().expect("VPROXY_TEST_NATS_URL/TOKEN");
    let suffix = support::unique();
    let dir = std::env::temp_dir().join(format!("vproxy-runner-archive-{suffix}"));
    std::fs::create_dir_all(&dir).unwrap();
    let origin = upstream::start(&[upstream::HOST, "cdn.upstream.test"]).await;
    let port = origin.addr.port();
    let token_file = support::private_file(&dir, "vnet-nats.token", &nats_token);
    let staging_url = format!("file://{}", dir.join("staging").display());
    let output_url = format!("file://{}", dir.join("evidence").display());

    let vnet_config = vnet::config::HarvesterConfig {
        nats_url: nats_url.clone(),
        nats_token_file: Some(token_file),
        nats_credentials_file: None,
        allow_insecure_local: false,
        capture_subject: format!("runner.{suffix}.vnet.capture"),
        receipt_subject: format!("runner.{suffix}.vnet.receipt"),
        dead_letter_subject: format!("runner.{suffix}.vnet.dlq"),
        consumer_name: format!("vnet-runner-{suffix}"),
        staging_url: staging_url.clone(),
        staging_prefix: format!("runner-{suffix}/staging"),
        output_url: output_url.clone(),
        output_prefix: format!("runner-{suffix}/captures"),
        index_prefix: format!("runner-{suffix}/index"),
        max_capture_bytes: 16 * 1024 * 1024,
        verify_concurrency: 4,
        batch_max_rows: 1,
        batch_max_bytes: 32 * 1024 * 1024,
        batch_flush_interval_ms: 200,
        ack_wait_seconds: 30,
        max_ack_pending: 100,
        missing_object_attempts: 3,
    };
    vnet_config.validate().unwrap();
    let client = async_nats::ConnectOptions::with_token(nats_token.clone())
        .connect(&nats_url)
        .await
        .unwrap();
    let js = jetstream::new(client);
    vnet::ingest::init_streams(&js, &vnet_config).await.unwrap();
    let names = Names {
        namespace: format!("vproxy-runner-{suffix}"),
        work: format!("runner.{suffix}.work"),
        capture: vnet_config.capture_subject.clone(),
        failure: format!("runner.{suffix}.failure"),
        consumer: format!("vproxy-runner-{suffix}"),
    };
    for (label, subject) in [("WORK", &names.work), ("FAILURE", &names.failure)] {
        js.get_or_create_stream(jetstream::stream::Config {
            name: format!("VPROXYRUNNER_{suffix}_{label}"),
            subjects: vec![subject.clone()],
            duplicate_window: Duration::from_secs(120),
            ..Default::default()
        })
        .await
        .unwrap();
    }

    let mut loaded = support::config(
        &dir,
        &names,
        &nats_url,
        &nats_token,
        port,
        &origin.ca_pem,
        &Settings {
            staging_prefix: vnet_config.staging_prefix.clone(),
            ..Default::default()
        },
    );
    loaded.config.capture_policies.insert(
        "pdf".into(),
        serde_json::from_value(serde_json::json!({
            "max_response_bytes": 1048576, "capture_statuses": ["200-299"],
            "content_types": ["application/pdf"], "follow_redirects": false,
            "max_attempts": 1, "retry_after_cap_seconds": 1, "backoff_base_ms": 100
        }))
        .unwrap(),
    );
    let tls = proxy_tls(&dir);
    let listen_addr = free_addr();
    let mut runner = runner_settings(&listen_addr, &dir, &tls, "pdf");
    runner.archive_index = Some(vproxy::config::StagingConfig {
        url: output_url.clone(),
        prefix: vnet_config.index_prefix.clone(),
    });
    loaded.config.listen.runner_egress = Some(runner);
    let namespace = loaded.config.namespace.clone();
    let deps = vproxy::Dependencies::production(&loaded).unwrap();
    let vproxy = support::start(loaded, deps);

    let staging = vnet::store::open(&staging_url).unwrap();
    let output = vnet::store::open(&output_url).unwrap();
    let harvester = vnet::pipeline::Harvester::new(vnet_config.clone(), js.clone(), staging, output.clone());
    let vnet_stop = Arc::new(Notify::new());
    let stop = vnet_stop.clone();
    let vnet_task = tokio::spawn(async move { harvester.run(async move { stop.notified().await }).await });
    let receipts = watch_receipts(&js, &vnet_config.receipt_subject).await;
    wait_listening(&listen_addr).await;

    let runner = Runner {
        addr: listen_addr.clone(),
        proxy: connector(&[tls.ca.clone()]),
        origin: connector(&pem_certs(&origin.ca_pem)),
    };

    // The runner: tunnel to the origin, load the page, select the download,
    // and keep its exact bytes plus what it observed.
    let authority = format!("{}:{port}", upstream::HOST);
    let mut page_tls = runner.tunnel(&authority).await;
    let (page_status, _, page) = get(&mut page_tls, "/pages/filing").await;
    assert_eq!(page_status, 200);
    drop(page_tls);
    let mut pdf_tls = runner.tunnel(&authority).await;
    let (status, headers, pdf) = get(&mut pdf_tls, "/pages/filing.pdf").await;
    drop(pdf_tls);
    assert_eq!(pdf, upstream::FIXTURE_PDF);
    let fixture_sha = hex::encode(sha2::Sha256::digest(upstream::FIXTURE_PDF));
    let pdf_url = format!("https://{authority}/pages/filing.pdf");
    let submission = RunnerSubmission {
        schema_version: SUBMISSION_SCHEMA_VERSION,
        observation_key: "texas-filings@2026-11-12T00:00:00Z".into(),
        job_path: "/pages/filing".into(),
        requested_url: pdf_url.clone(),
        effective_url: pdf_url.clone(),
        status,
        response_headers: headers.iter().map(|(n, v)| HeaderField(n.clone(), v.clone())).collect(),
        fetched_at: chrono::Utc::now(),
        remote_ip: Some("127.0.0.1".into()),
        sha256: hex::encode(sha2::Sha256::digest(&pdf)),
    };

    // Rejections before anything is staged.
    let (code, _) = runner.submit(&RunnerSubmission { sha256: "0".repeat(64), ..submission.clone() }, &pdf).await;
    assert_eq!(code, 422, "sha mismatch must be refused");
    let foreign = "https://evil.example/pages/filing.pdf".to_string();
    let (code, _) = runner
        .submit(&RunnerSubmission { effective_url: foreign.clone(), requested_url: foreign, ..submission.clone() }, &pdf)
        .await;
    assert_eq!(code, 403, "out-of-policy URL must be refused");
    let (code, _) = runner.submit(&submission, &page).await;
    assert_eq!(code, 422, "page bytes under the PDF's sha must be refused");

    // Accepted: staged, manifest committed, CaptureRef published.
    let started = Instant::now();
    let (code, body) = runner.submit(&submission, &pdf).await;
    assert_eq!(code, 202, "{}", String::from_utf8_lossy(&body));
    let capture: CaptureRef = serde_json::from_slice(&body).unwrap();
    capture.validate().unwrap();
    assert_eq!(capture.namespace, namespace);
    assert_eq!(capture.body.sha256, fixture_sha);
    assert_eq!(capture.body.size, upstream::FIXTURE_PDF.len() as u64);
    assert_eq!(capture.effective_url, pdf_url);
    assert!(capture.redacted_headers.contains(&"set-cookie".to_string()));

    // vnet commits the WARC and emits the receipt.
    let deadline = Instant::now() + Duration::from_secs(30);
    let receipt = loop {
        if let Some(r) = receipts.find(&capture.capture_id).into_iter().next() {
            break r;
        }
        assert!(Instant::now() < deadline, "no receipt for {}", capture.capture_id);
        tokio::time::sleep(Duration::from_millis(50)).await;
    };
    println!("runner submit → WARC receipt in {:?}", started.elapsed());
    assert_eq!(receipt.payload_sha256, fixture_sha);
    assert_eq!(receipt.payload_bytes, upstream::FIXTURE_PDF.len() as u64);
    let (archived_ref, record) = archived(&output, &receipt).await;
    assert_eq!(archived_ref.capture_id, capture.capture_id);
    assert_eq!(warc_payload(&record), upstream::FIXTURE_PDF, "WARC payload differs from the fixture PDF");
    assert_eq!(warc_header(&record, "WARC-Target-URI"), Some(pdf_url.as_str()));
    assert!(warc_header(&record, "WARC-Payload-Digest").is_some_and(|d| d.starts_with("sha256:")));

    // Same acquisition again: same capture, nothing restaged, one receipt.
    let (code, body) = runner.submit(&submission, &pdf).await;
    assert_eq!(code, 200);
    let replay: CaptureRef = serde_json::from_slice(&body).unwrap();
    assert_eq!(replay.capture_id, capture.capture_id);
    assert_eq!(replay.attempt_id, capture.attempt_id);
    // Same acquisition with different bytes is a conflict.
    let mut altered = pdf.clone();
    altered.push(b'\n');
    let (code, _) = runner
        .submit(&RunnerSubmission { sha256: hex::encode(sha2::Sha256::digest(&altered)), ..submission.clone() }, &altered)
        .await;
    assert_eq!(code, 409);
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(receipts.find(&capture.capture_id).len(), 1, "one logical capture");
    let counters = vproxy.handles.runner_egress.clone().unwrap();
    assert_eq!(counters.submissions_staged.load(Ordering::Relaxed), 1);
    assert_eq!(counters.submissions_replayed.load(Ordering::Relaxed), 1);

    // Separate pass: the real Sact Vhttp runner (undici ProxyAgent → this
    // TLS listener → CONNECT → origin), then its archive handoff, under its
    // own acquisition identity. Needs SACT_NODE_DIR=<sact>/services/node.
    match std::env::var("SACT_NODE_DIR") {
        Err(_) => { vnet_stop.notify_one(); vnet_task.await.unwrap().unwrap(); },
        Ok(node_dir) => {
            let listen_port = listen_addr.rsplit_once(':').unwrap().1.to_owned();
            let probe = serde_json::json!({
                "job": {
                    "schema_version": 1, "path": "/pages/filing.pdf",
                    "observation_key": "texas-filings-vhttp@2026-11-12T00:00:00Z"
                },
                "binding": {
                    "input_contract": "target-job-v1", "output_contract": "target-capture-v1",
                    "target_connection_id": "target", "store_connection_id": "store",
                    "store_id": "primary", "bucket": "valle-objects",
                    "input_prefix": "targets/jobs", "output_prefix": "targets/captures",
                    "allowed_paths": ["/pages/"], "methods": ["GET"],
                    "user_agent": "ValleHttpArchive/0.1",
                    "maximum_input_bytes": 65536, "maximum_output_bytes": 1048576,
                    "timeout_ms": 10000
                },
                "target": {
                    "schema_version": 1, "resource_id": "target", "kind": "http_target",
                    "base_url": format!("https://{authority}"),
                    "proxy_url": format!("https://127.0.0.1:{listen_port}"),
                    "proxy_token": TOKEN,
                    "proxy_ca_pem": tls.ca_pem,
                }
            });
            // Pause archive commits for a fresh run, then restart and replay
            // the same observation. Vhttp must wait and recover the staged
            // bytes without repeating the request to the origin.
            vnet_stop.notify_one();
            vnet_task.await.unwrap().unwrap();
            let origin_ca = dir.join("ca.pem");
            let hits_before = origin.recorder.hits("/pages/filing.pdf");
            let run_probe = |mut probe: serde_json::Value, timeout: u64| {
                probe["binding"]["timeout_ms"] = timeout.into();
                let node_dir = node_dir.clone();
                let origin_ca = origin_ca.clone();
                tokio::task::spawn_blocking(move || {
                    std::process::Command::new("node")
                        .arg(format!("{node_dir}/tests/archive-probe.ts"))
                        .arg(probe.to_string())
                        .env("NODE_EXTRA_CA_CERTS", origin_ca)
                        .output()
                        .unwrap()
                })
            };
            let blocked = run_probe(probe.clone(), 1500).await.unwrap();
            assert!(!blocked.status.success(), "staging alone released the PDF");
            assert!(String::from_utf8_lossy(&blocked.stdout).contains("WARC archive has not committed"), "{}", String::from_utf8_lossy(&blocked.stdout));
            assert_eq!(origin.recorder.hits("/pages/filing.pdf"), hits_before + 1);

            let harvester = vnet::pipeline::Harvester::new(
                vnet_config.clone(), js.clone(), vnet::store::open(&staging_url).unwrap(), output.clone()
            );
            let stop = vnet_stop.clone();
            let restarted = tokio::spawn(async move { harvester.run(async move { stop.notified().await }).await });
            let probe_out = run_probe(probe, 10000).await.unwrap();
            let stdout = String::from_utf8_lossy(&probe_out.stdout);
            assert!(probe_out.status.success(), "vhttp replay failed: {stdout} {}", String::from_utf8_lossy(&probe_out.stderr));
            let result: serde_json::Value = serde_json::from_str(stdout.trim()).unwrap();
            assert_eq!(result["status"], 200);
            assert_eq!(result["sha256"], fixture_sha.as_str());
            assert_eq!(result["archive"]["receipt"]["payload_sha256"], fixture_sha.as_str());
            assert_eq!(origin.recorder.hits("/pages/filing.pdf"), hits_before + 1, "replay fetched the origin again");
            let vhttp_id = result["archive"]["capture_id"].as_str().unwrap().to_owned();
            assert_ne!(vhttp_id, capture.capture_id);
            let deadline = Instant::now() + Duration::from_secs(30);
            let receipt = loop {
                if let Some(r) = receipts.find(&vhttp_id).into_iter().next() {
                    break r;
                }
                assert!(Instant::now() < deadline, "no receipt for vhttp capture {vhttp_id}");
                tokio::time::sleep(Duration::from_millis(50)).await;
            };
            let (vhttp_ref, record) = archived(&output, &receipt).await;
            assert_eq!(vhttp_ref.target, "docs");
            assert_eq!(warc_payload(&record), upstream::FIXTURE_PDF, "Vhttp WARC payload differs from the fixture PDF");
            assert_eq!(warc_header(&record, "WARC-Target-URI"), Some(pdf_url.as_str()));
            assert_eq!(counters.submissions_staged.load(Ordering::Relaxed), 2);
            assert!(counters.opened.load(Ordering::Relaxed) >= 3);
            vnet_stop.notify_one();
            restarted.await.unwrap().unwrap();
        }
    }

    vproxy.shutdown().await;
    for subject in [&names.work, &names.failure, &vnet_config.capture_subject, &vnet_config.receipt_subject, &vnet_config.dead_letter_subject] {
        if let Ok(name) = js.stream_by_subject(subject).await {
            let _ = js.delete_stream(name).await;
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
}
