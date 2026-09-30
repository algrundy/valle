#![allow(dead_code)]
pub mod upstream;

use async_nats::jetstream::{
    self,
    consumer::{AckPolicy, DeliverPolicy, pull},
    stream,
};
use async_trait::async_trait;
use futures_util::{StreamExt, stream::BoxStream};
use object_store::{
    CopyOptions, GetOptions, GetResult, ListResult, MultipartUpload, ObjectMeta, ObjectStore,
    PutMultipartOptions, PutOptions, PutPayload, PutResult, path::Path,
};
use std::{
    collections::HashMap,
    fmt,
    io::Write,
    net::IpAddr,
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokio::sync::Notify;
use vcapture::{
    capture::{CaptureRef, FetchFailure},
    instructions::TemplateRef,
    page::{PageFetchJob, PageMethod, PageWork, capture_id},
};
use vproxy::resolve::Resolver;

pub const SECRET: &str = "sk-live-TOPSECRET-0123456789";

pub fn nats_env() -> Option<(String, String)> {
    Some((
        std::env::var("VPROXY_TEST_NATS_URL").ok()?,
        std::env::var("VPROXY_TEST_NATS_TOKEN").ok()?,
    ))
}

pub fn unique() -> String {
    format!(
        "{}{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    )
}

pub fn private_file(dir: &std::path::Path, name: &str, contents: &str) -> PathBuf {
    use std::os::unix::fs::OpenOptionsExt;
    let path = dir.join(name);
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .truncate(true)
        .write(true)
        .mode(0o600)
        .open(&path)
        .unwrap();
    file.write_all(contents.as_bytes()).unwrap();
    path
}

/// Object store wrapper whose operations fail while `fail` is set.
#[derive(Debug)]
pub struct FlakyStore {
    pub inner: Arc<dyn ObjectStore>,
    pub fail: Arc<AtomicBool>,
}

impl fmt::Display for FlakyStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "FlakyStore({})", self.inner)
    }
}

impl FlakyStore {
    fn check(&self) -> object_store::Result<()> {
        if self.fail.load(Ordering::SeqCst) {
            Err(object_store::Error::Generic {
                store: "flaky",
                source: "injected storage outage".into(),
            })
        } else {
            Ok(())
        }
    }
}

#[async_trait]
impl ObjectStore for FlakyStore {
    async fn put_opts(
        &self,
        location: &Path,
        payload: PutPayload,
        opts: PutOptions,
    ) -> object_store::Result<PutResult> {
        self.check()?;
        self.inner.put_opts(location, payload, opts).await
    }
    async fn put_multipart_opts(
        &self,
        location: &Path,
        opts: PutMultipartOptions,
    ) -> object_store::Result<Box<dyn MultipartUpload>> {
        self.check()?;
        self.inner.put_multipart_opts(location, opts).await
    }
    async fn get_opts(
        &self,
        location: &Path,
        options: GetOptions,
    ) -> object_store::Result<GetResult> {
        self.check()?;
        self.inner.get_opts(location, options).await
    }
    fn delete_stream(
        &self,
        locations: BoxStream<'static, object_store::Result<Path>>,
    ) -> BoxStream<'static, object_store::Result<Path>> {
        self.inner.delete_stream(locations)
    }
    fn list(&self, prefix: Option<&Path>) -> BoxStream<'static, object_store::Result<ObjectMeta>> {
        self.inner.list(prefix)
    }
    fn list_with_offset(
        &self,
        prefix: Option<&Path>,
        offset: &Path,
    ) -> BoxStream<'static, object_store::Result<ObjectMeta>> {
        self.inner.list_with_offset(prefix, offset)
    }
    async fn list_with_delimiter(&self, prefix: Option<&Path>) -> object_store::Result<ListResult> {
        self.inner.list_with_delimiter(prefix).await
    }
    async fn copy_opts(
        &self,
        from: &Path,
        to: &Path,
        options: CopyOptions,
    ) -> object_store::Result<()> {
        self.check()?;
        self.inner.copy_opts(from, to, options).await
    }
}

/// Answers from a fixed table; anything else fails. Used for hosts that are
/// not covered by the target's `test_resolve` overrides (rebinding tests).
pub struct TableResolver(pub HashMap<String, Vec<IpAddr>>);

#[async_trait]
impl Resolver for TableResolver {
    async fn resolve(&self, host: &str) -> std::io::Result<Vec<IpAddr>> {
        self.0
            .get(host)
            .cloned()
            .ok_or_else(|| std::io::Error::from(std::io::ErrorKind::NotFound))
    }
}

pub struct Names {
    pub namespace: String,
    pub work: String,
    pub capture: String,
    pub failure: String,
    pub consumer: String,
}

impl Names {
    pub fn new(suffix: &str) -> Self {
        Self {
            namespace: format!("vproxy-test-{suffix}"),
            work: format!("vproxytest.{suffix}.work"),
            capture: format!("vproxytest.{suffix}.capture"),
            failure: format!("vproxytest.{suffix}.failure"),
            consumer: format!("vproxy-test-{suffix}"),
        }
    }
}

pub struct Settings {
    pub drain_seconds: u64,
    pub max_in_flight: usize,
    /// `None` = `file://<dir>/staging`; `Some("s3://bucket")` = MinIO.
    pub staging_url: Option<String>,
    pub staging_prefix: String,
    pub rate_per_second: f64,
    pub target_concurrency: usize,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            drain_seconds: 3,
            max_in_flight: 16,
            staging_url: None,
            staging_prefix: "vproxy".into(),
            rate_per_second: 500.0,
            target_concurrency: 8,
        }
    }
}

pub fn config(
    dir: &std::path::Path,
    names: &Names,
    nats_url: &str,
    nats_token: &str,
    port: u16,
    ca_pem: &str,
    settings: &Settings,
) -> vproxy::config::Loaded {
    let token_file = private_file(dir, "nats.token", nats_token);
    let secret_file = private_file(dir, "docs.key", SECRET);
    let ca_file = dir.join("ca.pem");
    std::fs::write(&ca_file, ca_pem).unwrap();
    let local = serde_json::json!({"upstream.test": "127.0.0.1", "cdn.upstream.test": "127.0.0.1", "wrong.test": "127.0.0.1"});
    let timeouts = serde_json::json!({"dns_ms": 1000, "connect_ms": 1000, "tls_ms": 2000, "header_ms": 1500, "idle_ms": 1000, "total_ms": 10000});
    let target = |host: &str, private: bool, credential: bool, timeouts: &serde_json::Value| {
        serde_json::json!({
            "scheme": "https", "host": host, "port": port,
            "redirect_hosts": ["cdn.upstream.test", "rebind.upstream.test"],
            "allowed_path_prefixes": ["/pages"],
            "allowed_methods": ["GET", "HEAD"],
            "max_redirects": 3,
            "credential": if credential { serde_json::json!("docs-key") } else { serde_json::Value::Null },
            "max_concurrency": settings.target_concurrency,
            "rate_limit": {"requests_per_second": settings.rate_per_second, "burst": 100},
            "timeouts": timeouts,
            "allow_private_cidrs": if private { serde_json::json!(["127.0.0.0/8"]) } else { serde_json::json!([]) },
            "test_resolve": local,
            "test_ca_file": ca_file,
        })
    };
    let fast = serde_json::json!({"dns_ms": 500, "connect_ms": 500, "tls_ms": 1000, "header_ms": 500, "idle_ms": 700, "total_ms": 4000});
    let value = serde_json::json!({
        "schema_version": 1,
        "namespace": names.namespace,
        "dangerous_local_test_mode": true,
        "nats": {
            "url": nats_url, "token_file": token_file,
            "work_subject": names.work, "capture_subject": names.capture, "failure_subject": names.failure,
            "consumer_name": names.consumer, "ack_wait_seconds": 30, "max_ack_pending": 256
        },
        "staging": {
            "url": settings.staging_url.clone().unwrap_or_else(|| format!("file://{}", dir.join("staging").display())),
            "prefix": settings.staging_prefix,
        },
        "listen": {"uds_path": dir.join("run/egress.sock")},
        "limits": {
            "max_in_flight": settings.max_in_flight, "memory_budget_bytes": 256 * 1024 * 1024,
            "buffer_bytes_per_capture": if settings.staging_url.is_some() { 5 * 1024 * 1024 } else { 1024 * 1024 },
            "drain_seconds": settings.drain_seconds,
            "dependency_pause_seconds": 1, "pingora_threads": 2, "upstream_keepalive_pool_size": 64
        },
        "targets": {
            "docs": target("upstream.test", true, true, &timeouts),
            "slow": target("upstream.test", true, false, &fast),
            "ssrf": target("upstream.test", false, false, &timeouts),
            "wrongcert": target("wrong.test", true, false, &timeouts),
        },
        "user_agent_profiles": {
            "research": {"user_agent": "ValleResearch/1.0 (+https://example.org/contact)", "accept": "text/html,*/*;q=0.8", "accept_encoding": "gzip"}
        },
        "capture_policies": {
            "html": {
                "max_response_bytes": 1048576, "capture_statuses": ["200-299", "404"],
                "content_types": ["text/html", "text/plain"], "follow_redirects": true,
                "max_attempts": 4, "retry_after_cap_seconds": 2, "backoff_base_ms": 100
            },
            "fail-fast": {
                "max_response_bytes": 1048576, "capture_statuses": ["200-299"],
                "content_types": ["text/html"], "follow_redirects": true,
                "max_attempts": 2, "retry_after_cap_seconds": 1, "backoff_base_ms": 100
            }
        },
        "credentials": {"docs-key": {"header": "authorization", "prefix": "Bearer ", "value_file": secret_file}},
        "templates": [{
            "schema_version": 1,
            "template": {"id": "fetch-page", "revision": 1},
            "limits": {"max_steps": 1, "max_fetches": 6, "max_total_bytes": 8388608, "max_duration_ms": 60000},
            "steps": [{"op": "fetch_page"}]
        }]
    });
    vproxy::config::Loaded::from_config(serde_json::from_value(value).unwrap()).unwrap()
}

pub async fn create_streams(js: &jetstream::Context, names: &Names, suffix: &str) {
    for (label, subject) in [
        ("WORK", &names.work),
        ("CAPTURE", &names.capture),
        ("FAILURE", &names.failure),
    ] {
        js.get_or_create_stream(stream::Config {
            name: format!("VPROXYTEST_{suffix}_{label}"),
            subjects: vec![subject.clone()],
            storage: stream::StorageType::File,
            discard: stream::DiscardPolicy::New,
            duplicate_window: Duration::from_secs(120),
            ..Default::default()
        })
        .await
        .unwrap();
    }
}

pub async fn delete_streams(js: &jetstream::Context, names: &Names) {
    for subject in [&names.work, &names.capture, &names.failure] {
        if let Ok(name) = js.stream_by_subject(subject).await {
            let _ = js.delete_stream(name).await;
        }
    }
}

struct Trigger(Arc<Notify>);

#[async_trait]
impl pingora::server::ShutdownSignalWatch for Trigger {
    async fn recv(&self) -> pingora::server::ShutdownSignal {
        self.0.notified().await;
        pingora::server::ShutdownSignal::GracefulTerminate
    }
}

pub struct Running {
    pub handles: vproxy::Handles,
    stop: Arc<Notify>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Running {
    /// Graceful terminate (like SIGTERM); blocks until Pingora has exited.
    pub async fn shutdown(mut self) -> Duration {
        let started = std::time::Instant::now();
        self.stop.notify_one();
        let thread = self.thread.take().unwrap();
        tokio::task::spawn_blocking(move || thread.join().unwrap())
            .await
            .unwrap();
        started.elapsed()
    }
}

pub fn start(loaded: vproxy::config::Loaded, deps: vproxy::Dependencies) -> Running {
    let (server, handles) = vproxy::build_server(loaded, deps).unwrap();
    let stop = Arc::new(Notify::new());
    let trigger = Trigger(stop.clone());
    let thread = std::thread::spawn(move || {
        server.run(pingora::server::RunArgs {
            shutdown_signal: Box::new(trigger),
        })
    });
    Running {
        handles,
        stop,
        thread: Some(thread),
    }
}

pub fn work(
    namespace: &str,
    target: &str,
    method: PageMethod,
    path: &str,
    window: &str,
    policy: &str,
) -> PageWork {
    let job = PageFetchJob {
        schema_version: 1,
        target: target.into(),
        method,
        path: path.into(),
        user_agent_profile: "research".into(),
        capture_policy: policy.into(),
        observation_key: format!("test@{window}"),
        instruction: TemplateRef::fetch_page(),
        producer_ref: None,
    };
    let fetch_key = blake3::hash(
        format!("{namespace}|{target}|{path}|{window}|{policy}|{method:?}").as_bytes(),
    )
    .to_hex()
    .to_string();
    PageWork {
        schema_version: 1,
        namespace: namespace.into(),
        capture_id: capture_id(&fetch_key).unwrap(),
        job_id: PageWork::job_id_for(&fetch_key, 0),
        fetch_key,
        generation: 0,
        producer_id: "test".into(),
        evidence_required: true,
        job,
        admitted_at: chrono::Utc::now(),
    }
}

pub async fn submit(js: &jetstream::Context, subject: &str, work: &PageWork, message_id: &str) {
    let mut headers = async_nats::HeaderMap::new();
    headers.insert("Nats-Msg-Id", message_id);
    js.publish_with_headers(
        subject.to_owned(),
        headers,
        serde_json::to_vec(work).unwrap().into(),
    )
    .await
    .unwrap()
    .await
    .unwrap();
}

#[derive(Debug, Clone)]
#[allow(clippy::large_enum_variant)]
pub enum Outcome {
    Capture(CaptureRef),
    Failure(FetchFailure),
}

#[derive(Clone, Default)]
pub struct Collector {
    pub captures: Arc<Mutex<Vec<CaptureRef>>>,
    pub failures: Arc<Mutex<Vec<FetchFailure>>>,
}

impl Collector {
    pub async fn start(js: &jetstream::Context, names: &Names) -> Self {
        let collector = Self::default();
        for (subject, is_capture) in [(&names.capture, true), (&names.failure, false)] {
            let stream = js
                .get_stream(js.stream_by_subject(subject).await.unwrap())
                .await
                .unwrap();
            let consumer: jetstream::consumer::PullConsumer = stream
                .create_consumer(pull::Config {
                    deliver_policy: DeliverPolicy::All,
                    ack_policy: AckPolicy::None,
                    filter_subject: subject.clone(),
                    ..Default::default()
                })
                .await
                .unwrap();
            let collector = collector.clone();
            tokio::spawn(async move {
                let mut messages = consumer.messages().await.unwrap();
                while let Some(Ok(message)) = messages.next().await {
                    if is_capture {
                        collector
                            .captures
                            .lock()
                            .unwrap()
                            .push(serde_json::from_slice(&message.payload).unwrap());
                    } else {
                        collector
                            .failures
                            .lock()
                            .unwrap()
                            .push(serde_json::from_slice(&message.payload).unwrap());
                    }
                }
            });
        }
        collector
    }

    pub fn find(&self, capture_id: &str) -> Option<Outcome> {
        if let Some(c) = self
            .captures
            .lock()
            .unwrap()
            .iter()
            .find(|c| c.capture_id == capture_id)
        {
            return Some(Outcome::Capture(c.clone()));
        }
        self.failures
            .lock()
            .unwrap()
            .iter()
            .find(|f| f.capture_id == capture_id)
            .map(|f| Outcome::Failure(f.clone()))
    }

    pub async fn wait(&self, capture_id: &str, timeout: Duration) -> Outcome {
        let deadline = std::time::Instant::now() + timeout;
        loop {
            if let Some(outcome) = self.find(capture_id) {
                return outcome;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "timed out waiting for {capture_id}"
            );
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    }

    pub async fn capture(&self, capture_id: &str, timeout: Duration) -> CaptureRef {
        match self.wait(capture_id, timeout).await {
            Outcome::Capture(c) => c,
            Outcome::Failure(f) => {
                panic!("expected capture, got failure {:?}: {}", f.code, f.detail)
            }
        }
    }

    pub async fn failure(&self, capture_id: &str, timeout: Duration) -> FetchFailure {
        match self.wait(capture_id, timeout).await {
            Outcome::Failure(f) => f,
            Outcome::Capture(c) => panic!("expected failure, got capture with status {}", c.status),
        }
    }
}

/// Shared in-memory log sink, so tests can assert secrets never reach logs.
#[derive(Clone, Default)]
pub struct LogSink(pub Arc<Mutex<Vec<u8>>>);

impl std::io::Write for LogSink {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for LogSink {
    type Writer = LogSink;
    fn make_writer(&'a self) -> Self::Writer {
        self.clone()
    }
}

pub fn install_logs() -> LogSink {
    static SINK: std::sync::OnceLock<LogSink> = std::sync::OnceLock::new();
    SINK.get_or_init(|| {
        let sink = LogSink::default();
        // Maximum verbosity with the binary's own header-safety filter; a
        // module-specific directive must not bypass it either.
        unsafe {
            std::env::set_var(
                "RUST_LOG",
                "trace,pingora_proxy::proxy_h1=trace,pingora_core::protocols=trace",
            )
        };
        vproxy::init_logging("trace", sink.clone()).ok();
        if let Ok(path) = std::env::var("VPROXY_TEST_LOG_DUMP") {
            let dump = sink.clone();
            let previous = std::panic::take_hook();
            std::panic::set_hook(Box::new(move |info| {
                let _ = std::fs::write(&path, &*dump.0.lock().unwrap());
                previous(info);
            }));
        }
        sink
    })
    .clone()
}

pub fn staged_files(dir: &std::path::Path, capture_id: &str) -> Vec<PathBuf> {
    let bodies = dir.join("staging/vproxy/bodies").join(capture_id);
    std::fs::read_dir(bodies)
        .map(|entries| entries.filter_map(|e| e.ok()).map(|e| e.path()).collect())
        .unwrap_or_default()
}

pub fn manifest_exists(dir: &std::path::Path, capture_id: &str) -> bool {
    dir.join(format!("staging/vproxy/manifests/{capture_id}.json"))
        .exists()
}

pub fn read_body(dir: &std::path::Path, capture: &CaptureRef) -> Vec<u8> {
    std::fs::read(dir.join("staging/vproxy").join(&capture.body.key)).unwrap()
}
