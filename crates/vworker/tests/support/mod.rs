use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};

use async_trait::async_trait;
use bytes::Bytes;
use tokio::sync::Mutex;
use valle_core::{
    artifacts::{ArtifactResolver, VerifiedArtifact},
    audit::{AuditEvent, AuditEventKind, AuditFailurePolicy, WorkerIdentity},
    components::{
        AbiVersion, ComponentDescriptor, ComponentId, ComponentType, ComponentVersion, ContractId,
        HostCapability, WIT_CONTRACT_MEDIA_TYPE,
    },
    context::ExecutionContext,
    jobs::{InvocationLimits, Job, NativeServiceTarget, TypedObjectRef},
    objects::{ContentDigest, ObjectRef, SignedObjectRef},
    plans::{ComponentBinding, TramPlan},
    releases::{COMPONENT_DESCRIPTOR_PAYLOAD_KIND, COMPONENT_DESCRIPTOR_SCHEMA_VERSION},
    runtime::{
        CompiledVactComponent, ComponentFailure, ComponentInput, ComponentOutput, VactRuntime,
    },
    transport::{Delivery, FailureDisposition, ResultPublisher, WorkSource},
};
use vworker::{ComponentExecutor, PinnedPlanAuthorizer};

pub use valle_core::audit::AuditSink;

/// A `WorkSource` that never has anything to deliver. Tests that drive
/// `process` directly (bypassing the delivery loop) use this.
pub struct NoWork;

#[async_trait]
impl WorkSource for NoWork {
    async fn receive(&self) -> anyhow::Result<Option<Delivery>> {
        Ok(None)
    }
    async fn acknowledge(&self, _token: &str) -> anyhow::Result<()> {
        Ok(())
    }
    async fn fail(
        &self,
        _token: &str,
        _disposition: FailureDisposition,
        _reason: &str,
    ) -> anyhow::Result<()> {
        Ok(())
    }
}

/// A `WorkSource` that hands out a fixed queue of deliveries, then reports
/// no more work (ending the runner's delivery loop), while recording every
/// acknowledge/fail call so a test can assert on retry/dead-letter
/// decisions made by the runner around one delivery.
#[derive(Default)]
pub struct QueuedWork {
    deliveries: Mutex<VecDeque<Delivery>>,
    pub acknowledged: Mutex<Vec<String>>,
    pub failed: Mutex<Vec<(String, FailureDisposition, String)>>,
}

impl QueuedWork {
    pub fn new(deliveries: Vec<Delivery>) -> Self {
        Self {
            deliveries: Mutex::new(deliveries.into()),
            acknowledged: Mutex::new(Vec::new()),
            failed: Mutex::new(Vec::new()),
        }
    }
}

#[async_trait]
impl WorkSource for QueuedWork {
    async fn receive(&self) -> anyhow::Result<Option<Delivery>> {
        Ok(self.deliveries.lock().await.pop_front())
    }
    async fn acknowledge(&self, token: &str) -> anyhow::Result<()> {
        self.acknowledged.lock().await.push(token.to_owned());
        Ok(())
    }
    async fn fail(
        &self,
        token: &str,
        disposition: FailureDisposition,
        reason: &str,
    ) -> anyhow::Result<()> {
        self.failed
            .lock()
            .await
            .push((token.to_owned(), disposition, reason.to_owned()));
        Ok(())
    }
}

/// Fabricates a verified artifact for every object, and additionally
/// materializes a real file on disk for the one descriptor object each test
/// schedules — the executor genuinely reads and parses that file, so the
/// test double must behave like a real, if minimal, resolver.
pub struct Artifacts {
    descriptor_object: ObjectRef,
    descriptor_path: PathBuf,
}

static ARTIFACT_COUNTER: AtomicU64 = AtomicU64::new(0);

impl Artifacts {
    pub fn new(descriptor_object: ObjectRef, descriptor: &ComponentDescriptor) -> Self {
        let id = ARTIFACT_COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "vworker-test-descriptor-{}-{id}.json",
            std::process::id()
        ));
        std::fs::write(
            &path,
            serde_json::to_vec(descriptor).expect("serializable descriptor"),
        )
        .expect("write descriptor fixture");
        Self {
            descriptor_object,
            descriptor_path: path,
        }
    }
}

#[async_trait]
impl ArtifactResolver for Artifacts {
    async fn resolve(&self, object: &ObjectRef) -> anyhow::Result<VerifiedArtifact> {
        Ok(VerifiedArtifact::from_verified_path(
            PathBuf::from(object.object_key()),
            object.digest().clone(),
            object.size_bytes(),
        ))
    }

    async fn resolve_signed(&self, object: &SignedObjectRef) -> anyhow::Result<VerifiedArtifact> {
        anyhow::ensure!(
            object.object == self.descriptor_object,
            "unexpected signed object resolution in test double"
        );
        Ok(VerifiedArtifact::from_verified_path(
            self.descriptor_path.clone(),
            object.object.digest().clone(),
            object.object.size_bytes(),
        ))
    }
}

pub struct Compiled;

/// A `VactRuntime` that records whether `compile`/`execute` were ever
/// invoked, so a test can prove a component never ran before authorization
/// completed.
#[derive(Default)]
pub struct Engine {
    pub compiled: AtomicU64,
    pub executed: AtomicU64,
    pub configurations: Mutex<Vec<BTreeMap<String, String>>>,
}

#[async_trait]
impl VactRuntime for Engine {
    async fn compile(
        &self,
        _descriptor: &ComponentDescriptor,
        _component: &VerifiedArtifact,
        _wit_contract: &VerifiedArtifact,
    ) -> anyhow::Result<Arc<CompiledVactComponent>> {
        self.compiled.fetch_add(1, Ordering::Relaxed);
        Ok(Arc::new(Compiled))
    }

    async fn execute(
        &self,
        _component: Arc<CompiledVactComponent>,
        _job_id: &str,
        _binding_id: &str,
        configuration: &BTreeMap<String, String>,
        _inputs: &[ComponentInput],
        _descriptor: &ComponentDescriptor,
        _limits: &InvocationLimits,
        _execution: &ExecutionContext,
    ) -> Result<Vec<ComponentOutput>, ComponentFailure> {
        self.executed.fetch_add(1, Ordering::Relaxed);
        self.configurations.lock().await.push(configuration.clone());
        Ok(vec![ComponentOutput {
            contract: ContractId::declared("records.csv.json").expect("valid contract"),
            bytes: Bytes::from_static(br#"[{"cik":"123","name":"Acme"}]"#),
            emitted_records: 1,
        }])
    }

    async fn shutdown(&self) -> Result<(), ComponentFailure> {
        Ok(())
    }
}

#[derive(Default)]
pub struct Publisher(pub Mutex<Vec<ComponentOutput>>);

#[async_trait]
impl ResultPublisher for Publisher {
    async fn publish(&self, _job: &Job, outputs: &[ComponentOutput]) -> anyhow::Result<()> {
        self.0.lock().await.extend_from_slice(outputs);
        Ok(())
    }
}

/// Always fails to publish, to exercise the retryable-failure path through
/// a runner's delivery loop without needing the engine itself to fail.
pub struct FailingPublisher;

#[async_trait]
impl ResultPublisher for FailingPublisher {
    async fn publish(&self, _job: &Job, _outputs: &[ComponentOutput]) -> anyhow::Result<()> {
        anyhow::bail!("publication unavailable")
    }
}

#[derive(Default)]
pub struct AuditRecorder {
    pub events: Mutex<Vec<AuditEvent>>,
    pub fail: bool,
}

#[async_trait]
impl AuditSink for AuditRecorder {
    async fn record(&self, event: &AuditEvent) -> anyhow::Result<()> {
        if self.fail {
            anyhow::bail!("audit unavailable");
        }
        self.events.lock().await.push(event.clone());
        Ok(())
    }
}

impl AuditRecorder {
    pub async fn any(&self, matches: impl Fn(&AuditEventKind) -> bool) -> bool {
        self.events
            .lock()
            .await
            .iter()
            .any(|event| matches(&event.kind))
    }
}

pub fn identity() -> anyhow::Result<Arc<WorkerIdentity>> {
    Ok(Arc::new(WorkerIdentity {
        system_id: "csv-transform".into(),
        deployment_id: "development".into(),
        instance_id: "worker-1".into(),
        plan_digest: ContentDigest::blake3("b".repeat(64))?,
    }))
}

pub fn object(key: &str, media_type: &str) -> anyhow::Result<ObjectRef> {
    ObjectRef::immutable(
        "local",
        "dev",
        key,
        ContentDigest::blake3("a".repeat(64))?,
        32,
        media_type,
    )
}

pub const BINDING_ID: &str = "csv-to-json";
pub const SERVICE_BINDING_ID: &str = "csv-service";

pub fn binding() -> anyhow::Result<ComponentBinding> {
    worker_binding(BINDING_ID)
}

pub fn worker_binding(id: &str) -> anyhow::Result<ComponentBinding> {
    Ok(ComponentBinding {
        id: id.into(),
        component_type: ComponentType::Worker,
        component_id: ComponentId::declared("valle.csv-to-json")?,
        version: Some(ComponentVersion::declared("0.1.0")?),
        configuration: BTreeMap::new(),
        accepts: BTreeSet::from([ContractId::declared("document.csv")?]),
        emits: BTreeSet::from([ContractId::declared("records.csv.json")?]),
        capabilities: BTreeSet::new(),
        limits: InvocationLimits {
            maximum_memory_bytes: 64 * 1024 * 1024,
            maximum_fuel: 10_000_000,
            timeout_ms: 5_000,
            maximum_output_bytes: 1024 * 1024,
        },
    })
}

pub fn service_binding() -> anyhow::Result<ComponentBinding> {
    Ok(ComponentBinding {
        id: SERVICE_BINDING_ID.into(),
        component_type: ComponentType::Service,
        component_id: ComponentId::declared("valle.csv-to-json")?,
        version: Some(ComponentVersion::declared("0.1.0")?),
        configuration: BTreeMap::new(),
        accepts: BTreeSet::from([ContractId::declared("document.csv")?]),
        emits: BTreeSet::from([ContractId::declared("records.csv.json")?]),
        capabilities: BTreeSet::new(),
        limits: InvocationLimits {
            maximum_memory_bytes: 64 * 1024 * 1024,
            maximum_fuel: 10_000_000,
            timeout_ms: 5_000,
            maximum_output_bytes: 1024 * 1024,
        },
    })
}

pub fn tram(bindings: Vec<ComponentBinding>) -> anyhow::Result<Arc<TramPlan>> {
    tram_with_scope(bindings, valle_core::plans::ScopePolicy::PublicOnly)
}

/// A tram that admits tenant-scoped work, for the tests that need to prove a
/// private job's identity reaches the service.
pub fn tram_with_scope(
    bindings: Vec<ComponentBinding>,
    scope: valle_core::plans::ScopePolicy,
) -> anyhow::Result<Arc<TramPlan>> {
    use valle_core::{
        audit::{AuditFailurePolicy as Policy, AuditPlan, AuditSinkPlan},
        plans::{InputTransport, OutputTransport, SecurityPlan, TransportPlan, WorkerPlan},
    };
    Ok(Arc::new(TramPlan {
        schema_version: 2,
        system_id: "csv-transform".into(),
        tram_id: "extract".into(),
        bindings,
        systems: vec![],
        // Routes are dispatched by Vroster from worker outputs; vworker does not dispatch directly.
        routes: vec![],
        page_index: vec![],
        transport: TransportPlan {
            input: InputTransport::Local,
            output: OutputTransport::Stdout,
        },
        security: SecurityPlan { scope },
        audit: AuditPlan {
            sink: AuditSinkPlan::Snoop {
                subject: "valle.audit.csv-transform".into(),
            },
            failure_policy: Policy::Required,
        },
        worker: WorkerPlan {
            artifact_cache_bytes: 256 * 1024 * 1024,
            compiled_cache_bytes: 256 * 1024 * 1024,
            maximum_concurrency: 1,
        },
    }))
}

pub fn descriptor() -> anyhow::Result<ComponentDescriptor> {
    let wit_contract = ObjectRef::immutable(
        "primary",
        "virgil-components",
        "contracts/blake3/ab/abcdef1234567890.wit",
        ContentDigest::blake3("a".repeat(64))?,
        2048,
        WIT_CONTRACT_MEDIA_TYPE,
    )?;
    Ok(ComponentDescriptor {
        component_id: ComponentId::declared("valle.csv-to-json")?,
        version: ComponentVersion::declared("0.1.0")?,
        abi: AbiVersion::declared("valle:vact-demo@0.1.0")?,
        artifact: object("csv-to-json.wasm", "application/wasm+component")?,
        accepts: BTreeSet::from([ContractId::declared("document.csv")?]),
        emits: BTreeSet::from([ContractId::declared("records.csv.json")?]),
        required_capabilities: BTreeSet::new(),
        default_limits: None,
        wit_contract,
        catalog: valle_core::components::ComponentCatalog::minimal(
            "catalog/csv-to-json",
            "CSV to JSON",
            "Converts CSV documents into JSON records.",
            valle_core::components::ComponentCatalogKind::Extractor,
            valle_core::components::ComponentExecutionMode::Job,
            "extractor",
            "documents",
            &BTreeSet::from([ContractId::declared("document.csv")?]),
            &BTreeSet::from([ContractId::declared("records.csv.json")?]),
        ),
    })
}

pub fn descriptor_ref(object: ObjectRef) -> SignedObjectRef {
    SignedObjectRef {
        payload_kind: COMPONENT_DESCRIPTOR_PAYLOAD_KIND.to_owned(),
        schema_version: COMPONENT_DESCRIPTOR_SCHEMA_VERSION,
        object,
        signing_key_id: "development".into(),
        signature: vec![1],
    }
}

pub fn job(binding_id: &str, descriptor_object: ObjectRef) -> anyhow::Result<Job> {
    Ok(Job {
        schema_version: 2,
        id: "job-1".into(),
        idempotency_key: "csv-test-1".into(),
        execution: ExecutionContext::public("execution-1", "trace-1"),
        binding_id: binding_id.into(),
        descriptor_ref: Some(descriptor_ref(descriptor_object)),
        native_service: None,
        inputs: vec![TypedObjectRef {
            contract: ContractId::declared("document.csv")?,
            object: object("companies.csv", "text/csv")?,
        }],
        attempt: 0,
        workflow: None,
    })
}

/// A service-lane job: it names the native service its binding runs and,
/// unlike a component job, carries no WASM descriptor at all.
pub fn service_job(binding_id: &str) -> anyhow::Result<Job> {
    Ok(Job {
        schema_version: 2,
        id: "job-1".into(),
        idempotency_key: "csv-test-1".into(),
        execution: ExecutionContext::public("execution-1", "trace-1"),
        binding_id: binding_id.into(),
        descriptor_ref: None,
        native_service: Some(NativeServiceTarget {
            service_id: ComponentId::declared("valle.csv-to-json")?,
            version: ComponentVersion::declared("0.1.0")?,
            image: valle_core::services::OciImageReference::pinned(
                "registry.local/valle/csv-service",
                ContentDigest::sha256("c".repeat(64))?,
            )?,
            transform: None,
        }),
        inputs: vec![TypedObjectRef {
            contract: ContractId::declared("document.csv")?,
            object: object("companies.csv", "text/csv")?,
        }],
        attempt: 0,
        workflow: None,
    })
}

pub fn capability_ungranted() -> HostCapability {
    HostCapability::HttpApprovedSource
}

/// Builds the `ComponentExecutor` shared by every runner lane test, wired
/// to the given plan/artifacts/engine/audit doubles with a `Required`
/// audit-failure policy (the production default).
pub fn executor(
    tram_plan: Arc<TramPlan>,
    artifacts: Arc<Artifacts>,
    engine: Arc<Engine>,
    audit: Arc<AuditRecorder>,
) -> anyhow::Result<Arc<ComponentExecutor>> {
    executor_with_policy(
        tram_plan,
        artifacts,
        engine,
        audit,
        AuditFailurePolicy::Required,
    )
}

pub fn executor_with_policy(
    tram_plan: Arc<TramPlan>,
    artifacts: Arc<Artifacts>,
    engine: Arc<Engine>,
    audit: Arc<AuditRecorder>,
    audit_failure_policy: AuditFailurePolicy,
) -> anyhow::Result<Arc<ComponentExecutor>> {
    let authorizer = Arc::new(PinnedPlanAuthorizer::new(&tram_plan));
    Ok(Arc::new(ComponentExecutor::new(
        tram_plan,
        artifacts,
        engine,
        authorizer,
        audit,
        audit_failure_policy,
        identity()?,
    )?))
}

// ---------------------------------------------------------------------------
// Service lane
// ---------------------------------------------------------------------------

/// Records the references a service lane published, without materializing
/// anything: the whole point of the lane is that these bytes are never read.
#[derive(Default)]
pub struct ReferencePublisher(pub Mutex<Vec<valle_core::transport::PublishedOutput>>);

#[async_trait]
impl valle_core::transport::PublishedResultPublisher for ReferencePublisher {
    async fn publish_references(
        &self,
        _job: &Job,
        outputs: &[valle_core::transport::PublishedOutput],
    ) -> anyhow::Result<()> {
        self.0.lock().await.extend_from_slice(outputs);
        Ok(())
    }
}

#[async_trait]
impl valle_core::transport::PublishedResultPublisher for FailingPublisher {
    async fn publish_references(
        &self,
        _job: &Job,
        _outputs: &[valle_core::transport::PublishedOutput],
    ) -> anyhow::Result<()> {
        anyhow::bail!("publication unavailable")
    }
}

/// A listener that is not accepting yet, so the first attempts to reach it are
/// refused exactly as they are while a Sact container is still starting.
///
/// The port is reserved by binding and then dropping a listener, so nothing
/// else can claim it in between; the real listener appears only after
/// `bind_after`.
pub struct DelayedNativeService {
    base_url: String,
    token_file: PathBuf,
    _directory: TempDir,
}

impl DelayedNativeService {
    pub async fn start(delay: std::time::Duration) -> anyhow::Result<Self> {
        let probe = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let address = probe.local_addr()?;
        drop(probe);

        let requests = Arc::new(Mutex::new(Vec::new()));
        tokio::spawn(async move {
            tokio::time::sleep(delay).await;
            let Ok(listener) = tokio::net::TcpListener::bind(address).await else {
                return;
            };
            while let Ok((stream, _)) = listener.accept().await {
                let recorder = Arc::clone(&requests);
                tokio::spawn(async move {
                    let _ = serve_one(stream, MockBehavior::ok("{}"), recorder, Arc::default()).await;
                });
            }
        });

        let directory = TempDir::new();
        let token_file = directory.path().join("auth-token");
        std::fs::write(&token_file, MOCK_AUTH_TOKEN)?;
        Ok(Self {
            base_url: format!("http://{address}"),
            token_file,
            _directory: directory,
        })
    }

    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    pub fn token_file(&self) -> &Path {
        &self.token_file
    }
}

/// What the mock service does with a connection.
#[derive(Debug, Clone)]
pub enum MockBehavior {
    /// Answer with this status and body.
    Respond { status: u16, body: String },
    /// Accept the connection and never answer, so the caller's deadline is
    /// what ends the exchange.
    Hang,
    /// Accept and close without answering, which the client sees as a reset.
    Close,
    /// Answer the identity handshake with this instead of the default, so a
    /// test can present a contradictory or still-starting service.
    Identity { status: u16, body: String },
    /// Answer with a chunked body that declares no length and keeps going
    /// past the worker's response cap.
    Flood,
}

impl MockBehavior {
    pub fn ok(body: impl Into<String>) -> Self {
        Self::Respond {
            status: 200,
            body: body.into(),
        }
    }

    /// An identity handshake answering as some other service.
    pub fn identity(service_id: &str, deployment_id: &str) -> Self {
        Self::Identity {
            status: 200,
            body: format!(r#"{{"service_id":"{service_id}","deployment_id":"{deployment_id}"}}"#),
        }
    }

    /// An identity handshake that fails with a status rather than a body.
    pub fn identity_status(status: u16) -> Self {
        Self::Identity {
            status,
            body: r#"{"code":"service_unavailable","message":"starting","retryable":true}"#
                .to_owned(),
        }
    }

    pub fn failure(status: u16, code: &str) -> Self {
        Self::Respond {
            status,
            body: format!(
                r#"{{"request_id":"request-1","code":"{code}","message":"refused","retryable":true}}"#
            ),
        }
    }
}

/// One request the mock service saw, kept so a test can assert on the
/// credential and identity headers Vworker actually sent.
#[derive(Debug, Clone)]
pub struct RecordedRequest {
    pub method: String,
    pub path: String,
    pub headers: BTreeMap<String, String>,
    pub body: String,
}

impl RecordedRequest {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .get(&name.to_ascii_lowercase())
            .map(String::as_str)
    }
}

/// A minimal loopback HTTP server standing in for the Sact service in the
/// pod beside the worker.
///
/// Handwritten rather than pulled from a framework so the test owns exactly
/// what goes on the wire — including the failure shapes (a hang, a reset) that
/// a framework would not let it produce.
pub struct MockNativeService {
    pub requests: Arc<Mutex<Vec<RecordedRequest>>>,
    /// Hung invocations whose caller closed the connection, which is how a
    /// real service learns the work was abandoned.
    pub abandoned: Arc<std::sync::atomic::AtomicUsize>,
    base_url: String,
    token_file: PathBuf,
    _directory: TempDir,
}

/// The token the mock and the worker both use.
pub const MOCK_AUTH_TOKEN: &str = "mock-native-service-token-0123456789";

impl MockNativeService {
    pub async fn start(behavior: MockBehavior) -> anyhow::Result<Self> {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let address = listener.local_addr()?;
        let requests = Arc::new(Mutex::new(Vec::new()));
        let abandoned = Arc::new(std::sync::atomic::AtomicUsize::new(0));

        let recorder = Arc::clone(&requests);
        let closed = Arc::clone(&abandoned);
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let recorder = Arc::clone(&recorder);
                let closed = Arc::clone(&closed);
                let behavior = behavior.clone();
                tokio::spawn(async move {
                    let _ = serve_one(stream, behavior, recorder, closed).await;
                });
            }
        });

        let directory = TempDir::new();
        let token_file = directory.path().join("auth-token");
        std::fs::write(&token_file, format!("{MOCK_AUTH_TOKEN}\n"))?;
        Ok(Self {
            requests,
            abandoned,
            base_url: format!("http://{address}"),
            token_file,
            _directory: directory,
        })
    }

    /// An address nothing is listening on, so a connection to it is refused.
    pub async fn unreachable() -> anyhow::Result<(String, PathBuf, TempDir)> {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let address = listener.local_addr()?;
        drop(listener);

        let directory = TempDir::new();
        let token_file = directory.path().join("auth-token");
        std::fs::write(&token_file, MOCK_AUTH_TOKEN)?;
        Ok((format!("http://{address}"), token_file, directory))
    }

    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    pub fn token_file(&self) -> &Path {
        &self.token_file
    }

    pub async fn recorded(&self) -> Vec<RecordedRequest> {
        self.requests.lock().await.clone()
    }
}

async fn serve_one(
    mut stream: tokio::net::TcpStream,
    behavior: MockBehavior,
    recorder: Arc<Mutex<Vec<RecordedRequest>>>,
    abandoned: Arc<std::sync::atomic::AtomicUsize>,
) -> anyhow::Result<()> {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

    // Read the head, then exactly the declared body. A client that sends no
    // `Content-Length` sends no body, which is what `GET /v1/info` does.
    let mut buffer = Vec::new();
    let mut chunk = [0_u8; 1024];
    let head_end = loop {
        if let Some(index) = buffer.windows(4).position(|window| window == b"\r\n\r\n") {
            break index + 4;
        }
        let read = stream.read(&mut chunk).await?;
        if read == 0 {
            return Ok(());
        }
        buffer.extend_from_slice(&chunk[..read]);
    };

    let head = String::from_utf8_lossy(&buffer[..head_end]).into_owned();
    let mut lines = head.lines();
    let request_line = lines.next().unwrap_or_default();
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or_default().to_owned();
    let path = parts.next().unwrap_or_default().to_owned();

    let mut headers = BTreeMap::new();
    for line in lines {
        if let Some((name, value)) = line.split_once(':') {
            headers.insert(name.trim().to_ascii_lowercase(), value.trim().to_owned());
        }
    }
    let content_length: usize = headers
        .get("content-length")
        .and_then(|value| value.parse().ok())
        .unwrap_or(0);

    let mut body = buffer[head_end..].to_vec();
    while body.len() < content_length {
        let read = stream.read(&mut chunk).await?;
        if read == 0 {
            break;
        }
        body.extend_from_slice(&chunk[..read]);
    }

    recorder.lock().await.push(RecordedRequest {
        method,
        path: path.clone(),
        headers,
        body: String::from_utf8_lossy(&body).into_owned(),
    });

    match &behavior {
        // The identity handshake is answered whatever the invocation
        // behavior is, so a test can exercise an invocation failure on a
        // service that started up correctly.
        // The identity handshake is answered whichever invocation behavior is
        // configured, except when the behavior is itself an identity answer.
        _ if path == "/v1/info" => match &behavior {
            MockBehavior::Identity { status, body } => {
                write_response(&mut stream, *status, body).await
            }
            _ => {
                let body = r#"{"service_id":"csv-service","deployment_id":"development"}"#;
                write_response(&mut stream, 200, body).await
            }
        },
        MockBehavior::Respond { status, body } => write_response(&mut stream, *status, body).await,
        MockBehavior::Close => {
            stream.shutdown().await?;
            Ok(())
        }
        MockBehavior::Hang => {
            let mut probe = [0_u8; 1];
            tokio::select! {
                _ = tokio::time::sleep(std::time::Duration::from_secs(60)) => {}
                read = stream.read(&mut probe) => {
                    if matches!(read, Ok(0) | Err(_)) {
                        abandoned.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    }
                }
            }
            Ok(())
        }
        // An identity-only behavior answers the handshake above; anything
        // else reaching it means a test invoked a service configured purely
        // to describe itself.
        MockBehavior::Identity { .. } => write_response(&mut stream, 501, "{}").await,
        MockBehavior::Flood => {
            stream
                .write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n\
                      Transfer-Encoding: chunked\r\n\r\n",
                )
                .await?;
            // Well past the worker's 1 MiB ceiling, in chunks small enough
            // that it must stop mid-stream rather than after the last one.
            let filler = "a".repeat(64 * 1024);
            for _ in 0..64 {
                let chunk = format!("{:x}\r\n{filler}\r\n", filler.len());
                if stream.write_all(chunk.as_bytes()).await.is_err() {
                    // The worker hung up, which is the behavior under test.
                    return Ok(());
                }
            }
            Ok(())
        }
    }
}

async fn write_response(
    stream: &mut tokio::net::TcpStream,
    status: u16,
    body: &str,
) -> anyhow::Result<()> {
    use tokio::io::AsyncWriteExt as _;

    let response = format!(
        "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(response.as_bytes()).await?;
    stream.flush().await?;
    Ok(())
}

/// Builds the service lane's executor against a mock loopback service.
pub async fn native_executor(
    tram_plan: Arc<TramPlan>,
    base_url: &str,
    token_file: &Path,
    audit: Arc<AuditRecorder>,
) -> anyhow::Result<Arc<vworker::NativeServiceExecutor>> {
    let client = Arc::new(
        vworker::NativeServiceClient::connect(
            base_url,
            token_file.to_str().expect("utf-8 path"),
            "development",
        )
        .await?,
    );
    let authorizer = Arc::new(PinnedPlanAuthorizer::new(&tram_plan));
    Ok(Arc::new(vworker::NativeServiceExecutor::new(
        tram_plan,
        client,
        authorizer,
        audit,
        AuditFailurePolicy::Required,
        identity()?,
    )?))
}

/// Minimal scratch directory helper so the worker keeps no test-only
/// dependency on an external crate.
pub struct TempDir(PathBuf);

impl TempDir {
    #[allow(clippy::new_without_default)]
    pub fn new() -> Self {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let unique = COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "vworker-service-test-{}-{unique}",
            std::process::id()
        ));
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
