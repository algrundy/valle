use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    path::PathBuf,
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
    jobs::{InvocationLimits, Job, TypedObjectRef},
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
    use valle_core::{
        audit::{AuditFailurePolicy as Policy, AuditPlan, AuditSinkPlan},
        plans::{
            InputTransport, OutputTransport, ScopePolicy, SecurityPlan, TransportPlan, WorkerPlan,
        },
    };
    Ok(Arc::new(TramPlan {
        schema_version: 2,
        system_id: "csv-transform".into(),
        tram_id: "extract".into(),
        bindings,
        systems: vec![],
        transport: TransportPlan {
            input: InputTransport::Local,
            output: OutputTransport::Stdout,
        },
        security: SecurityPlan {
            scope: ScopePolicy::PublicOnly,
        },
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
        descriptor_ref: descriptor_ref(descriptor_object),
        inputs: vec![TypedObjectRef {
            contract: ContractId::declared("document.csv")?,
            object: object("companies.csv", "text/csv")?,
        }],
        attempt: 0,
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
