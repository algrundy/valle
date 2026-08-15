use std::{
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::{SystemTime, UNIX_EPOCH},
};

use virgil_core::{
    artifacts::ArtifactResolver,
    audit::{
        AuditEvent, AuditEventKind, AuditFailurePolicy, AuditOutput, AuditSink, JobDisposition,
        ObjectOperation, WorkerIdentity,
    },
    cache::ComponentCache,
    components::ComponentDescriptor,
    jobs::{InvocationLimits, Job},
    plans::{ComponentBinding, SubscriptionPlan},
    policy::ExecutionAuthorizer,
    runtime::{ComponentEngine, ComponentOutput},
    transport::{FailureDisposition, ResultPublisher, WorkSource},
};

use crate::WorkerError;

#[derive(Debug, Clone)]
pub struct WorkerConfig {
    pub dead_letter_after_attempt: u32,
    pub audit_failure_policy: AuditFailurePolicy,
}

impl Default for WorkerConfig {
    fn default() -> Self {
        Self {
            dead_letter_after_attempt: 3,
            audit_failure_policy: AuditFailurePolicy::Required,
        }
    }
}

/// The long-running worker. It owns every infrastructure client (NATS,
/// MinIO, cache, Wasmtime) for its whole lifetime, constructed once during
/// assembly and reused across jobs — WASM components never pull jobs or
/// connect to infrastructure directly. It also pins the `LanePlan` it was
/// deployed with for that same lifetime: every job is authorized against
/// this exact, unchanging plan.
pub struct Worker {
    config: WorkerConfig,
    lane: Arc<SubscriptionPlan>,
    source: Arc<dyn WorkSource>,
    artifacts: Arc<dyn ArtifactResolver>,
    components: Arc<dyn ComponentCache>,
    engine: Arc<dyn ComponentEngine>,
    authorizer: Arc<dyn ExecutionAuthorizer>,
    publisher: Arc<dyn ResultPublisher>,
    audit_sink: Arc<dyn AuditSink>,
    worker_identity: Arc<WorkerIdentity>,
    audit_sequence: AtomicU64,
}

impl Worker {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        config: WorkerConfig,
        lane: Arc<SubscriptionPlan>,
        source: Arc<dyn WorkSource>,
        artifacts: Arc<dyn ArtifactResolver>,
        components: Arc<dyn ComponentCache>,
        engine: Arc<dyn ComponentEngine>,
        authorizer: Arc<dyn ExecutionAuthorizer>,
        publisher: Arc<dyn ResultPublisher>,
        audit_sink: Arc<dyn AuditSink>,
        worker_identity: Arc<WorkerIdentity>,
    ) -> anyhow::Result<Self> {
        anyhow::ensure!(
            config.dead_letter_after_attempt > 0,
            "dead-letter attempt must be positive"
        );
        lane.validate()?;
        Ok(Self {
            config,
            lane,
            source,
            artifacts,
            components,
            engine,
            authorizer,
            publisher,
            audit_sink,
            worker_identity,
            audit_sequence: AtomicU64::new(1),
        })
    }

    pub async fn run(&self) -> anyhow::Result<()> {
        while let Some(delivery) = self.source.receive().await? {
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
                        continue;
                    }
                    self.source.acknowledge(&delivery.token).await?;
                }

                Err(error) => {
                    let disposition = if !error.retryable()
                        || delivery.job.attempt >= self.config.dead_letter_after_attempt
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
            .lane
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
        // The lane binding, not this descriptor, remains the authority: the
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
        let descriptor: ComponentDescriptor = serde_json::from_slice(&descriptor_bytes)
            .map_err(|error| WorkerError::Invalid(format!("invalid component descriptor: {error}")))?;
        descriptor
            .validate()
            .map_err(|error| WorkerError::Invalid(error.to_string()))?;

        let limits = binding
            .authorize_descriptor(&descriptor)
            .map_err(|error| WorkerError::Unauthorized(error.to_string()))?;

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
            inputs.push(artifact);
        }

        let digest = component.digest().hex();
        let compiled = match self
            .components
            .get(digest)
            .await
            .map_err(|error| WorkerError::Compilation(error.to_string()))?
        {
            Some(compiled) => {
                self.record_audit(
                    job,
                    AuditEventKind::ComponentCacheHit {
                        component_id: binding.id.clone(),
                        digest: component.digest().clone(),
                    },
                )
                .await?;
                compiled
            }
            None => {
                let compiled = self
                    .engine
                    .compile(&descriptor, &component)
                    .await
                    .map_err(|error| WorkerError::Compilation(error.to_string()))?;
                self.components
                    .insert(digest.to_owned(), Arc::clone(&compiled))
                    .await
                    .map_err(|error| WorkerError::Compilation(error.to_string()))?;
                self.record_audit(
                    job,
                    AuditEventKind::ComponentCompiled {
                        component_id: binding.id.clone(),
                        digest: component.digest().clone(),
                    },
                )
                .await?;
                compiled
            }
        };

        self.record_audit(
            job,
            AuditEventKind::ComponentStarted {
                component_id: binding.id.clone(),
            },
        )
        .await?;
        let outputs = match self
            .engine
            .execute(compiled, &inputs, &descriptor, &limits, &job.execution)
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
        object: &virgil_core::objects::ObjectRef,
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
            execution_id: Some(job.execution.execution_id.clone()),
            trace_id: Some(job.execution.trace_id.clone()),
            job_id: Some(job.id.clone()),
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
