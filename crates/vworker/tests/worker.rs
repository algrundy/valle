use std::{
    any::Any,
    collections::{BTreeSet, HashMap},
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};

use async_trait::async_trait;
use bytes::Bytes;
use tokio::sync::Mutex;
use virgil_core::{
    artifacts::{ArtifactResolver, VerifiedArtifact},
    audit::{AuditEvent, AuditEventKind, AuditFailurePolicy, AuditSink, WorkerIdentity},
    cache::ComponentCache,
    components::{AbiVersion, ComponentDescriptor, ComponentId, ComponentVersion, ContractId, HostCapability},
    context::ExecutionContext,
    jobs::{InvocationLimits, Job, TypedObjectRef},
    objects::{ContentDigest, ObjectRef, SignedObjectRef},
    plans::{ComponentBinding, SubscriptionPlan},
    policy::ExecutionAuthorizer,
    runtime::{CompiledComponent, ComponentEngine, ComponentFailure, ComponentOutput},
    transport::{Delivery, FailureDisposition, ResultPublisher, WorkSource},
};
use vworker::{Worker, WorkerConfig};

struct NoWork;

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

/// Fabricates a verified artifact for every object, and additionally
/// materializes a real file on disk for the one descriptor object each test
/// schedules — the worker now genuinely reads and parses that file, so the
/// test double must behave like a real, if minimal, resolver.
struct Artifacts {
    descriptor_object: ObjectRef,
    descriptor_path: PathBuf,
}

static ARTIFACT_COUNTER: AtomicU64 = AtomicU64::new(0);

impl Artifacts {
    fn new(descriptor_object: ObjectRef, descriptor: &ComponentDescriptor) -> Self {
        let id = ARTIFACT_COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "vworker-test-descriptor-{}-{id}.json",
            std::process::id()
        ));
        std::fs::write(&path, serde_json::to_vec(descriptor).expect("serializable descriptor"))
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

struct Compiled;

impl CompiledComponent for Compiled {
    fn estimated_bytes(&self) -> usize {
        1
    }
    fn as_any(&self) -> &dyn Any {
        self
    }
}

#[derive(Default)]
struct Components(Mutex<HashMap<String, Arc<dyn CompiledComponent>>>);

#[async_trait]
impl ComponentCache for Components {
    async fn get(&self, digest: &str) -> anyhow::Result<Option<Arc<dyn CompiledComponent>>> {
        Ok(self.0.lock().await.get(digest).cloned())
    }

    async fn insert(
        &self,
        digest: String,
        component: Arc<dyn CompiledComponent>,
    ) -> anyhow::Result<()> {
        self.0.lock().await.insert(digest, component);
        Ok(())
    }
}

struct Engine;

#[async_trait]
impl ComponentEngine for Engine {
    async fn compile(
        &self,
        _descriptor: &ComponentDescriptor,
        _component: &VerifiedArtifact,
    ) -> anyhow::Result<Arc<dyn CompiledComponent>> {
        Ok(Arc::new(Compiled))
    }

    async fn execute(
        &self,
        _component: Arc<dyn CompiledComponent>,
        _inputs: &[VerifiedArtifact],
        _descriptor: &ComponentDescriptor,
        _limits: &InvocationLimits,
        _execution: &ExecutionContext,
    ) -> Result<Vec<ComponentOutput>, ComponentFailure> {
        Ok(vec![ComponentOutput {
            contract: ContractId::declared("records.csv.json").expect("valid contract"),
            bytes: Bytes::from_static(br#"[{"cik":"123","name":"Acme"}]"#),
            emitted_records: 1,
        }])
    }
}

struct Allow;

#[async_trait]
impl ExecutionAuthorizer for Allow {
    async fn authorize_job(&self, _job: &Job) -> anyhow::Result<()> {
        Ok(())
    }
    async fn authorize_binding(
        &self,
        _job: &Job,
        _binding: &ComponentBinding,
    ) -> anyhow::Result<()> {
        Ok(())
    }
}

#[derive(Default)]
struct Publisher(Mutex<Vec<ComponentOutput>>);

#[async_trait]
impl ResultPublisher for Publisher {
    async fn publish(&self, _job: &Job, outputs: &[ComponentOutput]) -> anyhow::Result<()> {
        self.0.lock().await.extend_from_slice(outputs);
        Ok(())
    }
}

#[derive(Default)]
struct AuditRecorder {
    events: Mutex<Vec<AuditEvent>>,
    fail: bool,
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

fn identity() -> anyhow::Result<Arc<WorkerIdentity>> {
    Ok(Arc::new(WorkerIdentity {
        subsystem_id: "csv-transform".into(),
        deployment_id: "development".into(),
        instance_id: "worker-1".into(),
        plan_digest: ContentDigest::blake3("b".repeat(64))?,
    }))
}

fn object(key: &str, media_type: &str) -> anyhow::Result<ObjectRef> {
    ObjectRef::immutable(
        "local",
        "dev",
        key,
        ContentDigest::blake3("a".repeat(64))?,
        32,
        media_type,
    )
}

const BINDING_ID: &str = "csv-to-json";

fn binding() -> anyhow::Result<ComponentBinding> {
    Ok(ComponentBinding {
        id: BINDING_ID.into(),
        component_id: ComponentId::declared("virgil.csv-to-json")?,
        version: Some(ComponentVersion::declared("0.1.0")?),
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

fn lane(bindings: Vec<ComponentBinding>) -> anyhow::Result<Arc<SubscriptionPlan>> {
    use virgil_core::{
        audit::{AuditFailurePolicy as Policy, AuditPlan, AuditSinkPlan},
        plans::{InputTransport, OutputTransport, ScopePolicy, SecurityPlan, TransportPlan, WorkerPlan},
    };
    Ok(Arc::new(SubscriptionPlan {
        schema_version: 2,
        subsystem_id: "csv-transform".into(),
        subscription_id: "extract".into(),
        bindings,
        transport: TransportPlan {
            input: InputTransport::Local,
            output: OutputTransport::Stdout,
        },
        security: SecurityPlan {
            scope: ScopePolicy::PublicOnly,
        },
        audit: AuditPlan {
            sink: AuditSinkPlan::Snoop {
                subject: "virgil.audit.csv-transform".into(),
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

fn descriptor() -> anyhow::Result<ComponentDescriptor> {
    Ok(ComponentDescriptor {
        component_id: ComponentId::declared("virgil.csv-to-json")?,
        version: ComponentVersion::declared("0.1.0")?,
        abi: AbiVersion::declared("virgil:vact-demo@0.1.0")?,
        artifact: object("csv-to-json.wasm", "application/wasm+component")?,
        accepts: BTreeSet::from([ContractId::declared("document.csv")?]),
        emits: BTreeSet::from([ContractId::declared("records.csv.json")?]),
        required_capabilities: BTreeSet::new(),
        default_limits: None,
    })
}

fn descriptor_ref(object: ObjectRef) -> SignedObjectRef {
    SignedObjectRef {
        payload_kind: "component_descriptor".into(),
        schema_version: 1,
        object,
        signing_key_id: "development".into(),
        signature: vec![1],
    }
}

fn job(binding_id: &str, descriptor_object: ObjectRef) -> anyhow::Result<Job> {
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

#[allow(clippy::too_many_arguments)]
fn worker(
    lane_plan: Arc<SubscriptionPlan>,
    artifacts: Arc<Artifacts>,
    components: Arc<Components>,
    publisher: Arc<Publisher>,
    audit: Arc<AuditRecorder>,
) -> anyhow::Result<Worker> {
    Worker::new(
        WorkerConfig::default(),
        lane_plan,
        Arc::new(NoWork),
        artifacts,
        components,
        Arc::new(Engine),
        Arc::new(Allow),
        publisher,
        audit,
        identity()?,
    )
}

#[tokio::test]
async fn executes_one_job_and_publishes_typed_output() -> anyhow::Result<()> {
    let descriptor_object = object(
        "descriptors/csv-to-json-0.1.0.json",
        "application/json",
    )?;
    let descriptor = descriptor()?;
    let artifacts = Arc::new(Artifacts::new(descriptor_object.clone(), &descriptor));
    let publisher = Arc::new(Publisher::default());
    let audit = Arc::new(AuditRecorder::default());
    let worker = worker(
        lane(vec![binding()?])?,
        artifacts,
        Arc::new(Components::default()),
        publisher.clone(),
        audit.clone(),
    )?;

    worker.process(&job(BINDING_ID, descriptor_object)?).await?;
    let outputs = publisher.0.lock().await;
    assert_eq!(outputs.len(), 1);
    assert_eq!(outputs[0].contract.as_str(), "records.csv.json");
    assert_eq!(outputs[0].emitted_records, 1);
    let events = audit.events.lock().await;
    assert!(
        events
            .iter()
            .any(|event| matches!(event.kind, AuditEventKind::ComponentCompleted { .. }))
    );
    assert!(
        events
            .iter()
            .any(|event| matches!(event.kind, AuditEventKind::ResultPublished { .. }))
    );
    Ok(())
}

#[tokio::test]
async fn second_execution_of_the_same_artifact_reports_a_component_cache_hit() -> anyhow::Result<()> {
    let descriptor_object = object(
        "descriptors/csv-to-json-0.1.0.json",
        "application/json",
    )?;
    let descriptor = descriptor()?;
    let artifacts = Arc::new(Artifacts::new(descriptor_object.clone(), &descriptor));
    let audit = Arc::new(AuditRecorder::default());
    let worker = worker(
        lane(vec![binding()?])?,
        artifacts,
        Arc::new(Components::default()),
        Arc::new(Publisher::default()),
        audit.clone(),
    )?;
    worker.process(&job(BINDING_ID, descriptor_object.clone())?).await?;
    worker.process(&job(BINDING_ID, descriptor_object)?).await?;
    let events = audit.events.lock().await;
    assert!(
        events
            .iter()
            .any(|event| matches!(event.kind, AuditEventKind::ComponentCacheHit { .. }))
    );
    Ok(())
}

#[tokio::test]
async fn required_audit_failure_stops_processing() -> anyhow::Result<()> {
    let descriptor_object = object(
        "descriptors/csv-to-json-0.1.0.json",
        "application/json",
    )?;
    let descriptor = descriptor()?;
    let artifacts = Arc::new(Artifacts::new(descriptor_object.clone(), &descriptor));
    let worker = worker(
        lane(vec![binding()?])?,
        artifacts,
        Arc::new(Components::default()),
        Arc::new(Publisher::default()),
        Arc::new(AuditRecorder {
            events: Mutex::new(Vec::new()),
            fail: true,
        }),
    )?;
    let error = worker
        .process(&job(BINDING_ID, descriptor_object)?)
        .await
        .expect_err("audit must fail");
    assert!(error.retryable());
    assert!(error.to_string().contains("required audit"));
    Ok(())
}

#[tokio::test]
async fn best_effort_audit_failure_does_not_stop_processing() -> anyhow::Result<()> {
    let descriptor_object = object(
        "descriptors/csv-to-json-0.1.0.json",
        "application/json",
    )?;
    let descriptor = descriptor()?;
    let artifacts = Arc::new(Artifacts::new(descriptor_object.clone(), &descriptor));
    let publisher = Arc::new(Publisher::default());
    let worker = Worker::new(
        WorkerConfig {
            dead_letter_after_attempt: 3,
            audit_failure_policy: AuditFailurePolicy::BestEffort,
        },
        lane(vec![binding()?])?,
        Arc::new(NoWork),
        artifacts,
        Arc::new(Components::default()),
        Arc::new(Engine),
        Arc::new(Allow),
        publisher.clone(),
        Arc::new(AuditRecorder {
            events: Mutex::new(Vec::new()),
            fail: true,
        }),
        identity()?,
    )?;
    worker.process(&job(BINDING_ID, descriptor_object)?).await?;
    assert_eq!(publisher.0.lock().await.len(), 1);
    Ok(())
}

#[tokio::test]
async fn unknown_binding_id_is_rejected() -> anyhow::Result<()> {
    let descriptor_object = object(
        "descriptors/csv-to-json-0.1.0.json",
        "application/json",
    )?;
    let descriptor = descriptor()?;
    let artifacts = Arc::new(Artifacts::new(descriptor_object.clone(), &descriptor));
    let worker = worker(
        lane(vec![binding()?])?,
        artifacts,
        Arc::new(Components::default()),
        Arc::new(Publisher::default()),
        Arc::new(AuditRecorder::default()),
    )?;
    let error = worker
        .process(&job("does-not-exist", descriptor_object)?)
        .await
        .expect_err("unknown binding id must be rejected");
    assert!(error.to_string().contains("unknown component binding id"));
    Ok(())
}

#[tokio::test]
async fn descriptor_with_wrong_component_id_is_rejected() -> anyhow::Result<()> {
    let descriptor_object = object(
        "descriptors/csv-to-json-0.1.0.json",
        "application/json",
    )?;
    let mut descriptor = descriptor()?;
    descriptor.component_id = ComponentId::declared("virgil.something-else")?;
    let artifacts = Arc::new(Artifacts::new(descriptor_object.clone(), &descriptor));
    let worker = worker(
        lane(vec![binding()?])?,
        artifacts,
        Arc::new(Components::default()),
        Arc::new(Publisher::default()),
        Arc::new(AuditRecorder::default()),
    )?;
    let error = worker
        .process(&job(BINDING_ID, descriptor_object)?)
        .await
        .expect_err("mismatched component id must be rejected");
    assert!(error.to_string().contains("does not match lane binding"));
    Ok(())
}

#[tokio::test]
async fn descriptor_with_wrong_version_is_rejected() -> anyhow::Result<()> {
    let descriptor_object = object(
        "descriptors/csv-to-json-0.1.0.json",
        "application/json",
    )?;
    let mut descriptor = descriptor()?;
    descriptor.version = ComponentVersion::declared("9.9.9")?;
    let artifacts = Arc::new(Artifacts::new(descriptor_object.clone(), &descriptor));
    let worker = worker(
        lane(vec![binding()?])?,
        artifacts,
        Arc::new(Components::default()),
        Arc::new(Publisher::default()),
        Arc::new(AuditRecorder::default()),
    )?;
    let error = worker
        .process(&job(BINDING_ID, descriptor_object)?)
        .await
        .expect_err("mismatched component version must be rejected");
    assert!(error.to_string().contains("does not match lane binding"));
    Ok(())
}

#[tokio::test]
async fn descriptor_capabilities_exceeding_the_binding_grant_are_rejected() -> anyhow::Result<()> {
    let descriptor_object = object(
        "descriptors/csv-to-json-0.1.0.json",
        "application/json",
    )?;
    let mut descriptor = descriptor()?;
    descriptor.required_capabilities = BTreeSet::from([HostCapability::HttpApprovedSource]);
    let artifacts = Arc::new(Artifacts::new(descriptor_object.clone(), &descriptor));
    // The binding grants no capabilities at all.
    let worker = worker(
        lane(vec![binding()?])?,
        artifacts,
        Arc::new(Components::default()),
        Arc::new(Publisher::default()),
        Arc::new(AuditRecorder::default()),
    )?;
    let error = worker
        .process(&job(BINDING_ID, descriptor_object)?)
        .await
        .expect_err("ungranted capability must be rejected");
    assert!(error.to_string().contains("capability"));
    Ok(())
}

#[tokio::test]
async fn descriptor_contracts_exceeding_the_binding_contracts_are_rejected() -> anyhow::Result<()> {
    let descriptor_object = object(
        "descriptors/csv-to-json-0.1.0.json",
        "application/json",
    )?;
    let mut descriptor = descriptor()?;
    descriptor
        .emits
        .insert(ContractId::declared("records.csv.extra")?);
    let artifacts = Arc::new(Artifacts::new(descriptor_object.clone(), &descriptor));
    let worker = worker(
        lane(vec![binding()?])?,
        artifacts,
        Arc::new(Components::default()),
        Arc::new(Publisher::default()),
        Arc::new(AuditRecorder::default()),
    )?;
    let error = worker
        .process(&job(BINDING_ID, descriptor_object)?)
        .await
        .expect_err("undeclared contract must be rejected");
    assert!(error.to_string().contains("contract"));
    Ok(())
}

#[tokio::test]
async fn input_contract_not_accepted_by_the_descriptor_is_rejected() -> anyhow::Result<()> {
    let descriptor_object = object(
        "descriptors/csv-to-json-0.1.0.json",
        "application/json",
    )?;
    let mut binding = binding()?;
    // Widen the binding so only the descriptor is the limiting factor.
    binding
        .accepts
        .insert(ContractId::declared("document.other")?);
    let descriptor = descriptor()?;
    let artifacts = Arc::new(Artifacts::new(descriptor_object.clone(), &descriptor));
    let worker = worker(
        lane(vec![binding])?,
        artifacts,
        Arc::new(Components::default()),
        Arc::new(Publisher::default()),
        Arc::new(AuditRecorder::default()),
    )?;
    let mut job = job(BINDING_ID, descriptor_object)?;
    job.inputs[0].contract = ContractId::declared("document.other")?;
    let error = worker
        .process(&job)
        .await
        .expect_err("input contract not accepted by descriptor must be rejected");
    assert!(error.to_string().contains("does not accept input contract"));
    Ok(())
}
