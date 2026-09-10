use std::{
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use valle_core::{
    artifacts::ArtifactResolver,
    audit::{
        AuditEvent, AuditEventKind, AuditFailurePolicy, AuditOutput, AuditSink, JobDisposition,
        ObjectOperation, WorkerIdentity,
    },
    components::ComponentDescriptor,
    jobs::{InvocationLimits, Job},
    plans::{ComponentBinding, TramPlan},
    policy::ExecutionAuthorizer,
    runtime::{ComponentInput, ComponentOutput, VactRuntime},
    runtime_status::RuntimeEventKind,
    transport::{Delivery, FailureDisposition, ResultPublisher, WorkSource},
};

use crate::{
    HealthFile, WorkerError, adapters::RuntimeStatusPublisher,
    component_cache::CompiledComponentCache,
};
use std::sync::Mutex;
use tokio::task::JoinSet;

#[derive(Debug, Clone)]
pub struct WorkerConfig {
    pub dead_letter_after_attempt: u32,
    pub audit_failure_policy: AuditFailurePolicy,
    pub heartbeat_interval: Duration,
}

impl Default for WorkerConfig {
    fn default() -> Self {
        Self {
            dead_letter_after_attempt: 3,
            audit_failure_policy: AuditFailurePolicy::Required,
            heartbeat_interval: Duration::from_secs(30),
        }
    }
}

/// The long-running worker. It owns every infrastructure client (NATS,
/// MinIO, cache, Wasmtime) for its whole lifetime, constructed once during
/// assembly and reused across jobs — WASM components never pull jobs or
/// connect to infrastructure directly. It also pins the `TramPlan` it was
/// deployed with for that same lifetime: every job is authorized against
/// this exact, unchanging tram plan.
pub struct Worker {
    config: WorkerConfig,
    tram: Arc<TramPlan>,
    source: Arc<dyn WorkSource>,
    artifacts: Arc<dyn ArtifactResolver>,
    components: Mutex<CompiledComponentCache>,
    engine: Arc<dyn VactRuntime>,
    authorizer: Arc<dyn ExecutionAuthorizer>,
    publisher: Arc<dyn ResultPublisher>,
    audit_sink: Arc<dyn AuditSink>,
    worker_identity: Arc<WorkerIdentity>,
    health: Option<Arc<HealthFile>>,
    audit_sequence: AtomicU64,
    runtime_status: Option<Arc<RuntimeStatusPublisher>>,
}

impl Worker {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        config: WorkerConfig,
        tram: Arc<TramPlan>,
        source: Arc<dyn WorkSource>,
        artifacts: Arc<dyn ArtifactResolver>,
        engine: Arc<dyn VactRuntime>,
        authorizer: Arc<dyn ExecutionAuthorizer>,
        publisher: Arc<dyn ResultPublisher>,
        audit_sink: Arc<dyn AuditSink>,
        worker_identity: Arc<WorkerIdentity>,
    ) -> anyhow::Result<Self> {
        anyhow::ensure!(
            config.dead_letter_after_attempt > 0,
            "dead-letter attempt must be positive"
        );
        anyhow::ensure!(
            !config.heartbeat_interval.is_zero(),
            "worker heartbeat interval must be positive"
        );
        tram.validate()?;
        let compiled_cache_bytes = tram.worker.compiled_cache_bytes;
        Ok(Self {
            config,
            tram,
            source,
            artifacts,
            components: Mutex::new(CompiledComponentCache::new(compiled_cache_bytes)),
            engine,
            authorizer,
            publisher,
            audit_sink,
            worker_identity,
            health: None,
            audit_sequence: AtomicU64::new(1),
            runtime_status: None,
        })
    }

    pub fn with_health(mut self, health: Arc<HealthFile>) -> Self {
        self.health = Some(health);
        self
    }

    /// Attaches the event-driven runtime-status publisher. Kept optional so
    /// tests and non-production assemblies can build a `Worker` without a
    /// NATS runtime-events stream.
    pub fn with_runtime_status(mut self, runtime_status: Arc<RuntimeStatusPublisher>) -> Self {
        self.runtime_status = Some(runtime_status);
        self
    }

    pub async fn run(self: Arc<Self>) -> anyhow::Result<()> {
        self.publish_runtime_status(RuntimeEventKind::Started)
            .await?;
        self.record_worker_audit(AuditEventKind::WorkerStarted)
            .await?;
        self.mark_healthy().await?;
        self.publish_runtime_status(RuntimeEventKind::Ready).await?;

        match self.run_loop().await {
            Ok(()) => {
                self.record_worker_audit(AuditEventKind::WorkerStopped)
                    .await?;
                if let Some(health) = &self.health {
                    health.mark_stopped().await?;
                }
                self.publish_runtime_status(RuntimeEventKind::Stopped)
                    .await?;
                Ok(())
            }
            Err(error) => {
                // Best-effort: the process is exiting on a fatal error
                // either way, and a publication failure here must not mask
                // the original failure.
                let _ = self
                    .publish_runtime_status(RuntimeEventKind::Failed {
                        reason: error.to_string(),
                        retryable: false,
                    })
                    .await;
                Err(error)
            }
        }
    }

    async fn run_loop(self: &Arc<Self>) -> anyhow::Result<()> {
        let mut heartbeat = tokio::time::interval(self.config.heartbeat_interval);
        heartbeat.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        heartbeat.tick().await;
        let maximum_concurrency = self.tram.worker.maximum_concurrency as usize;
        let mut tasks = JoinSet::new();
        let shutdown = shutdown_signal();
        tokio::pin!(shutdown);

        loop {
            if tasks.len() >= maximum_concurrency {
                join_task(&mut tasks).await?;
                continue;
            }
            tokio::select! {
                _ = &mut shutdown => {
                    tracing::info!("worker shutdown requested");
                    self.publish_runtime_status(RuntimeEventKind::Stopping).await?;
                    break;
                }
                _ = heartbeat.tick() => {
                    self.record_worker_audit(AuditEventKind::WorkerHeartbeat).await?;
                    self.publish_runtime_status(RuntimeEventKind::Heartbeat).await?;
                    self.mark_healthy().await?;
                }
                completed = tasks.join_next(), if !tasks.is_empty() => {
                    if let Some(completed) = completed {
                        completed??;
                    }
                }
                delivery = self.source.receive() => {
                    let Some(delivery) = delivery? else { break; };
                    let worker = Arc::clone(self);
                    tasks.spawn(async move { worker.process_delivery(delivery).await });
                }
            }
        }

        while !tasks.is_empty() {
            join_task(&mut tasks).await?;
        }
        Ok(())
    }

    async fn publish_runtime_status(&self, event: RuntimeEventKind) -> anyhow::Result<()> {
        if let Some(publisher) = &self.runtime_status {
            publisher.publish(event).await?;
        }
        Ok(())
    }

    async fn process_delivery(&self, delivery: Delivery) -> anyhow::Result<()> {
        match self.process(&delivery.job).await {
            Ok(()) => {
                if let Err(error) = self
                    .record_audit(
                        &delivery.job,
                        AuditEventKind::JobFinished {
                            disposition: JobDisposition::Acknowledged,
                        },
                    )
                    .await
                {
                    self.source
                        .fail(
                            &delivery.token,
                            FailureDisposition::Retry,
                            &error.to_string(),
                        )
                        .await?;
                    return Ok(());
                }
                self.source.acknowledge(&delivery.token).await?;
            }
            Err(error) => {
                let disposition = if !error.retryable()
                    || delivery.job.attempt.saturating_add(1)
                        >= self.config.dead_letter_after_attempt
                {
                    FailureDisposition::DeadLetter
                } else {
                    FailureDisposition::Retry
                };
                let audit_disposition = match disposition {
                    FailureDisposition::Retry => JobDisposition::Retry,
                    FailureDisposition::DeadLetter => JobDisposition::DeadLetter,
                };
                let _audit_result = self
                    .record_audit(
                        &delivery.job,
                        AuditEventKind::JobFinished {
                            disposition: audit_disposition,
                        },
                    )
                    .await;
                self.source
                    .fail(&delivery.token, disposition, &error.to_string())
                    .await?;
            }
        }
        self.mark_healthy().await?;
        Ok(())
    }

    async fn mark_healthy(&self) -> anyhow::Result<()> {
        if let Some(health) = &self.health {
            health.mark_healthy().await?;
        }
        Ok(())
    }

    pub async fn process(&self, job: &Job) -> Result<(), WorkerError> {
        self.record_audit(
            job,
            AuditEventKind::JobReceived {
                attempt: job.attempt,
            },
        )
        .await?;

        job.validate()
            .map_err(|error| WorkerError::Invalid(error.to_string()))?;

        match self.authorizer.authorize_job(job).await {
            Ok(()) => {
                self.record_audit(
                    job,
                    AuditEventKind::AuthorizationGranted { component_id: None },
                )
                .await?;
            }
            Err(error) => {
                self.record_audit(
                    job,
                    AuditEventKind::AuthorizationDenied {
                        component_id: None,
                        reason: error.to_string(),
                    },
                )
                .await?;

                return Err(WorkerError::Unauthorized(error.to_string()));
            }
        }

        // Before invoking anything, authorize the job against the plan this
        // worker was pinned to at assembly. An unknown binding id fails
        // closed, structurally, before any artifact is touched.
        let binding = self
            .tram
            .binding(&job.binding_id)
            .map_err(|error| WorkerError::Invalid(error.to_string()))?;

        self.invoke(job, binding).await
    }

    async fn invoke(&self, job: &Job, binding: &ComponentBinding) -> Result<(), WorkerError> {
        match self.authorizer.authorize_binding(job, binding).await {
            Ok(()) => {
                self.record_audit(
                    job,
                    AuditEventKind::AuthorizationGranted {
                        component_id: Some(binding.id.clone()),
                    },
                )
                .await?;
            }
            Err(error) => {
                self.record_audit(
                    job,
                    AuditEventKind::AuthorizationDenied {
                        component_id: Some(binding.id.clone()),
                        reason: error.to_string(),
                    },
                )
                .await?;
                return Err(WorkerError::Unauthorized(error.to_string()));
            }
        }

        // Retrieve and verify the signed descriptor, then deserialize it.
        // The tram binding, not this descriptor, remains the authority: the
        // descriptor is only ever checked to fit within it.
        let descriptor_artifact = self
            .artifacts
            .resolve_signed(&job.descriptor_ref)
            .await
            .map_err(|error| WorkerError::Artifact(error.to_string()))?;
        self.record_object_read(job, &job.descriptor_ref.object)
            .await?;
        let descriptor_bytes = tokio::fs::read(descriptor_artifact.path())
            .await
            .map_err(|error| WorkerError::Artifact(error.to_string()))?;
        let descriptor: ComponentDescriptor =
            serde_json::from_slice(&descriptor_bytes).map_err(|error| {
                WorkerError::Invalid(format!("invalid component descriptor: {error}"))
            })?;
        descriptor
            .validate()
            .map_err(|error| WorkerError::Invalid(error.to_string()))?;

        let limits = binding
            .authorize_descriptor(&descriptor)
            .map_err(|error| WorkerError::Unauthorized(error.to_string()))?;

        let wit_contract = self
            .artifacts
            .resolve(&descriptor.wit_contract)
            .await
            .map_err(|error| WorkerError::Artifact(error.to_string()))?;
        self.record_object_read(job, &descriptor.wit_contract)
            .await?;

        let component = self
            .artifacts
            .resolve(&descriptor.artifact)
            .await
            .map_err(|error| WorkerError::Artifact(error.to_string()))?;
        self.record_object_read(job, &descriptor.artifact).await?;

        let mut inputs = Vec::with_capacity(job.inputs.len());
        for input in &job.inputs {
            if !descriptor.accepts.contains(&input.contract) {
                return Err(WorkerError::Invalid(format!(
                    "component does not accept input contract {}",
                    input.contract.as_str()
                )));
            }
            let artifact = self
                .artifacts
                .resolve(&input.object)
                .await
                .map_err(|error| WorkerError::Artifact(error.to_string()))?;
            self.record_object_read(job, &input.object).await?;
            inputs.push(ComponentInput {
                contract: input.contract.clone(),
                artifact,
            });
        }

        let cache_key = format!(
            "{}:{}",
            component.digest().hex(),
            wit_contract.digest().hex()
        );
        // The LRU metadata is shared by concurrent deliveries, but compilation
        // is not. Keep the synchronous lock around only the tiny map mutation;
        // independent cache misses may compile concurrently. A second lookup
        // resolves the benign race where two jobs compile the same digest.
        let cached = self
            .components
            .lock()
            .map_err(|_| WorkerError::Compilation("component cache lock poisoned".into()))?
            .get(&cache_key);
        let (compiled, cache_hit) = if let Some(compiled) = cached {
            (compiled, true)
        } else {
            let candidate = self
                .engine
                .compile(&descriptor, &component, &wit_contract)
                .await
                .map_err(|error| WorkerError::Compilation(error.to_string()))?;
            let mut components = self
                .components
                .lock()
                .map_err(|_| WorkerError::Compilation("component cache lock poisoned".into()))?;
            if let Some(compiled) = components.get(&cache_key) {
                (compiled, true)
            } else {
                components.insert(cache_key, component.size_bytes(), Arc::clone(&candidate));
                (candidate, false)
            }
        };
        self.record_audit(
            job,
            if cache_hit {
                AuditEventKind::ComponentCacheHit {
                    component_id: binding.id.clone(),
                    digest: component.digest().clone(),
                }
            } else {
                AuditEventKind::ComponentCompiled {
                    component_id: binding.id.clone(),
                    digest: component.digest().clone(),
                }
            },
        )
        .await?;

        self.record_audit(
            job,
            AuditEventKind::ComponentStarted {
                component_id: binding.id.clone(),
            },
        )
        .await?;
        let outputs = match self
            .engine
            .execute(
                compiled,
                &job.binding_id,
                &inputs,
                &descriptor,
                &limits,
                &job.execution,
            )
            .await
        {
            Ok(outputs) => outputs,
            Err(failure) => {
                self.record_audit(
                    job,
                    AuditEventKind::ComponentFailed {
                        component_id: binding.id.clone(),
                        code: failure.code.clone(),
                        retryable: failure.retryable,
                    },
                )
                .await?;
                return Err(WorkerError::Execution {
                    message: format!("{}: {}", failure.code, failure.message),
                    retryable: failure.retryable,
                });
            }
        };
        validate_outputs(&descriptor, &limits, &outputs)?;
        let audit_outputs = audit_outputs(&outputs);
        self.record_audit(
            job,
            AuditEventKind::ComponentCompleted {
                component_id: binding.id.clone(),
                outputs: audit_outputs.clone(),
            },
        )
        .await?;
        self.publisher
            .publish(job, &outputs)
            .await
            .map_err(|error| WorkerError::Publication(error.to_string()))?;
        self.record_audit(
            job,
            AuditEventKind::ResultPublished {
                outputs: audit_outputs,
            },
        )
        .await
    }

    async fn record_object_read(
        &self,
        job: &Job,
        object: &valle_core::objects::ObjectRef,
    ) -> Result<(), WorkerError> {
        self.record_audit(
            job,
            AuditEventKind::ObjectAccessed {
                operation: ObjectOperation::Read,
                store_id: object.store_id().to_owned(),
                bucket: object.bucket().to_owned(),
                object_key: object.object_key().to_owned(),
                digest: object.digest().clone(),
            },
        )
        .await
    }

    async fn record_audit(&self, job: &Job, kind: AuditEventKind) -> Result<(), WorkerError> {
        self.record_event(Some(job), kind).await
    }

    async fn record_worker_audit(&self, kind: AuditEventKind) -> Result<(), WorkerError> {
        self.record_event(None, kind).await
    }

    async fn record_event(
        &self,
        job: Option<&Job>,
        kind: AuditEventKind,
    ) -> Result<(), WorkerError> {
        let sequence = self.audit_sequence.fetch_add(1, Ordering::Relaxed);
        let occurred_unix_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|error| WorkerError::Audit(error.to_string()))?
            .as_millis()
            .try_into()
            .map_err(|error| WorkerError::Audit(format!("audit timestamp overflow: {error}")))?;

        let event = AuditEvent {
            schema_version: 1,
            event_id: format!("{}:{sequence}", self.worker_identity.instance_id),
            occurred_unix_ms,
            worker: (*self.worker_identity).clone(),
            execution_id: job.map(|job| job.execution.execution_id.clone()),
            trace_id: job.map(|job| job.execution.trace_id.clone()),
            job_id: job.map(|job| job.id.clone()),
            kind,
        };
        match self.audit_sink.record(&event).await {
            Ok(()) => Ok(()),
            Err(error) if self.config.audit_failure_policy == AuditFailurePolicy::BestEffort => {
                tracing::warn!(event_id = %event.event_id, error = %error, "best-effort audit publication failed");
                Ok(())
            }
            Err(error) => Err(WorkerError::Audit(error.to_string())),
        }
    }
}

async fn join_task(tasks: &mut JoinSet<anyhow::Result<()>>) -> anyhow::Result<()> {
    if let Some(completed) = tasks.join_next().await {
        completed??;
    }
    Ok(())
}

#[cfg(unix)]
async fn shutdown_signal() {
    let terminate = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate());
    match terminate {
        Ok(mut terminate) => {
            tokio::select! {
                _ = tokio::signal::ctrl_c() => {}
                _ = terminate.recv() => {}
            }
        }
        Err(error) => {
            tracing::warn!(%error, "could not install SIGTERM handler; waiting for Ctrl-C");
            let _ = tokio::signal::ctrl_c().await;
        }
    }
}

#[cfg(not(unix))]
async fn shutdown_signal() {
    let _ = tokio::signal::ctrl_c().await;
}

fn audit_outputs(outputs: &[ComponentOutput]) -> Vec<AuditOutput> {
    outputs
        .iter()
        .map(|output| AuditOutput {
            contract: output.contract.clone(),
            size_bytes: u64::try_from(output.bytes.len()).unwrap_or(u64::MAX),
            emitted_records: output.emitted_records,
        })
        .collect()
}

fn validate_outputs(
    descriptor: &ComponentDescriptor,
    limits: &InvocationLimits,
    outputs: &[ComponentOutput],
) -> Result<(), WorkerError> {
    let mut bytes = 0_u64;
    for output in outputs {
        if !descriptor.emits.contains(&output.contract) {
            return Err(WorkerError::Invalid(format!(
                "component emitted undeclared contract {}",
                output.contract.as_str()
            )));
        }
        bytes = bytes
            .checked_add(u64::try_from(output.bytes.len()).map_err(|error| {
                WorkerError::Invalid(format!("output byte count overflow: {error}"))
            })?)
            .ok_or_else(|| WorkerError::Invalid("output byte count overflow".into()))?;
    }
    if bytes > limits.maximum_output_bytes {
        return Err(WorkerError::Invalid(format!(
            "component output is {bytes} bytes, exceeding the {}-byte invocation limit",
            limits.maximum_output_bytes
        )));
    }
    Ok(())
}
