use std::{
    any::Any,
    collections::{BTreeSet, HashMap},
    path::PathBuf,
    sync::Arc,
};

use async_trait::async_trait;
use bytes::Bytes;
use tokio::sync::Mutex;
use virgil_core::{
    artifacts::{ArtifactResolver, VerifiedArtifact},
    audit::{AuditEvent, AuditEventKind, AuditFailurePolicy, AuditSink, WorkerIdentity},
    cache::ComponentCache,
    components::{AbiVersion, ComponentDescriptor, ComponentId, ComponentVersion, ContractId},
    context::ExecutionContext,
    jobs::{ResolvedJob, ResolvedPipeline, ResolvedStage, TypedObjectRef},
    objects::{ContentDigest, ObjectRef, SignedObjectRef},
    plans::StageLimits,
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

struct Artifacts;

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
        self.resolve(&object.object).await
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
        _stage: &ResolvedStage,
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
    async fn authorize_job(&self, _job: &ResolvedJob) -> anyhow::Result<()> {
        Ok(())
    }
    async fn authorize_stage(
        &self,
        _job: &ResolvedJob,
        _stage: &ResolvedStage,
    ) -> anyhow::Result<()> {
        Ok(())
    }
}

#[derive(Default)]
struct Publisher(Mutex<Vec<ComponentOutput>>);

#[async_trait]
impl ResultPublisher for Publisher {
    async fn publish(&self, _job: &ResolvedJob, outputs: &[ComponentOutput]) -> anyhow::Result<()> {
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

fn job() -> anyhow::Result<ResolvedJob> {
    let component = object("csv-to-json.wasm", "application/wasm+component")?;
    let descriptor = ComponentDescriptor {
        component_id: ComponentId::declared("virgil.csv-to-json")?,
        version: ComponentVersion::declared("0.1.0")?,
        abi: AbiVersion::declared("virgil:vact-demo@0.1.0")?,
        artifact: component,
        accepts: BTreeSet::from([ContractId::declared("document.csv")?]),
        emits: BTreeSet::from([ContractId::declared("records.csv.json")?]),
        required_capabilities: BTreeSet::new(),
        default_limits: None,
    };
    Ok(ResolvedJob {
        schema_version: 1,
        id: "job-1".into(),
        idempotency_key: "csv-test-1".into(),
        execution: ExecutionContext::public("execution-1", "trace-1"),
        pipeline: ResolvedPipeline {
            stages: vec![ResolvedStage {
                id: "csv-to-json".into(),
                descriptor_ref: SignedObjectRef {
                    payload_kind: "component_descriptor".into(),
                    schema_version: 1,
                    object: object("descriptor.json", "application/json")?,
                    signing_key_id: "development".into(),
                    signature: vec![1],
                },
                descriptor,
                capabilities: BTreeSet::new(),
                limits: StageLimits {
                    maximum_memory_bytes: 64 * 1024 * 1024,
                    maximum_fuel: 10_000_000,
                    timeout_ms: 5_000,
                    maximum_output_bytes: 1024,
                },
            }],
        },
        inputs: vec![TypedObjectRef {
            contract: ContractId::declared("document.csv")?,
            object: object("companies.csv", "text/csv")?,
        }],
        attempt: 0,
    })
}

#[tokio::test]
async fn executes_one_resolved_stage_and_publishes_typed_output() -> anyhow::Result<()> {
    let publisher = Arc::new(Publisher::default());
    let audit = Arc::new(AuditRecorder::default());
    let worker = Worker::new(
        WorkerConfig::default(),
        Arc::new(NoWork),
        Arc::new(Artifacts),
        Arc::new(Components::default()),
        Arc::new(Engine),
        Arc::new(Allow),
        publisher.clone(),
        audit.clone(),
        identity()?,
    )?;

    worker.process(&job()?).await?;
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
async fn second_execution_reports_component_cache_hit() -> anyhow::Result<()> {
    let audit = Arc::new(AuditRecorder::default());
    let worker = Worker::new(
        WorkerConfig::default(),
        Arc::new(NoWork),
        Arc::new(Artifacts),
        Arc::new(Components::default()),
        Arc::new(Engine),
        Arc::new(Allow),
        Arc::new(Publisher::default()),
        audit.clone(),
        identity()?,
    )?;
    worker.process(&job()?).await?;
    worker.process(&job()?).await?;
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
    let worker = Worker::new(
        WorkerConfig::default(),
        Arc::new(NoWork),
        Arc::new(Artifacts),
        Arc::new(Components::default()),
        Arc::new(Engine),
        Arc::new(Allow),
        Arc::new(Publisher::default()),
        Arc::new(AuditRecorder {
            events: Mutex::new(Vec::new()),
            fail: true,
        }),
        identity()?,
    )?;
    let error = worker.process(&job()?).await.expect_err("audit must fail");
    assert!(error.retryable());
    assert!(error.to_string().contains("required audit"));
    Ok(())
}

#[tokio::test]
async fn best_effort_audit_failure_does_not_stop_processing() -> anyhow::Result<()> {
    let publisher = Arc::new(Publisher::default());
    let worker = Worker::new(
        WorkerConfig {
            dead_letter_after_attempt: 3,
            audit_failure_policy: AuditFailurePolicy::BestEffort,
        },
        Arc::new(NoWork),
        Arc::new(Artifacts),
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
    worker.process(&job()?).await?;
    assert_eq!(publisher.0.lock().await.len(), 1);
    Ok(())
}
