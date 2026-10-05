use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::{SystemTime, UNIX_EPOCH},
};

use valle_core::{
    artifacts::{ArtifactResolver, VerifiedArtifact},
    audit::{
        AuditEvent, AuditEventKind, AuditFailurePolicy, AuditOutput, AuditSink, ObjectOperation,
        WorkerIdentity,
    },
    components::ComponentDescriptor,
    jobs::{InvocationLimits, Job},
    plans::{ComponentBinding, SystemRunnerPlan},
    policy::ExecutionAuthorizer,
    runtime::{CompiledVactComponent, ComponentInput, ComponentOutput, VactRuntime},
};

use crate::{WorkerError, component_cache::CompiledComponentCache};

/// Everything a binding needs to hand a component to the runtime, collected
/// only after every structural and policy check has already passed. Both
/// runner lanes build one of these before touching Wasmtime, which prevents
/// either from accidentally skipping authorization.
pub struct AuthorizedComponent {
    pub descriptor: ComponentDescriptor,
    pub component: VerifiedArtifact,
    pub wit_contract: VerifiedArtifact,
    pub limits: InvocationLimits,
}

/// Resolves, authorizes, compiles, and executes components on behalf of
/// either runner lane. It owns every infrastructure client needed to do that
/// (artifact resolution, the compiled-component cache, the Wasmtime engine,
/// authorization policy, and audit publication) for the process lifetime, so
/// the two runner lanes differ only in how they receive and acknowledge
/// work, never in how a component is authorized or run.
pub struct ComponentExecutor {
    plan: Arc<SystemRunnerPlan>,
    artifacts: Arc<dyn ArtifactResolver>,
    compiled: Mutex<CompiledComponentCache>,
    engine: Arc<dyn VactRuntime>,
    authorizer: Arc<dyn ExecutionAuthorizer>,
    audit_sink: Arc<dyn AuditSink>,
    audit_failure_policy: AuditFailurePolicy,
    worker_identity: Arc<WorkerIdentity>,
    audit_sequence: AtomicU64,
}

impl ComponentExecutor {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        plan: Arc<SystemRunnerPlan>,
        artifacts: Arc<dyn ArtifactResolver>,
        engine: Arc<dyn VactRuntime>,
        authorizer: Arc<dyn ExecutionAuthorizer>,
        audit_sink: Arc<dyn AuditSink>,
        audit_failure_policy: AuditFailurePolicy,
        worker_identity: Arc<WorkerIdentity>,
    ) -> anyhow::Result<Self> {
        plan.validate()?;
        let compiled_cache_bytes = plan.worker.compiled_cache_bytes;
        Ok(Self {
            plan,
            artifacts,
            compiled: Mutex::new(CompiledComponentCache::new(compiled_cache_bytes)),
            engine,
            authorizer,
            audit_sink,
            audit_failure_policy,
            worker_identity,
            audit_sequence: AtomicU64::new(1),
        })
    }

    pub fn plan(&self) -> &Arc<SystemRunnerPlan> {
        &self.plan
    }

    pub async fn shutdown(&self) -> Result<(), WorkerError> {
        self.engine
            .shutdown()
            .await
            .map_err(|failure| WorkerError::Execution {
                message: format!("{}: {}", failure.code, failure.message),
                retryable: failure.retryable,
            })
    }

    /// Runs one job through every security check and the Wasmtime engine, in
    /// the fixed order every runner lane must preserve:
    ///
    /// validate job -> authorize job -> resolve binding from the pinned plan
    /// -> authorize binding -> verify signed descriptor -> validate
    /// descriptor -> authorize descriptor against binding -> resolve exact
    /// WIT and WASM -> resolve inputs -> compile/cache -> execute -> validate
    /// outputs.
    ///
    /// Publishing the outputs and acknowledging the delivery are the
    /// caller's responsibility: a runner is not secure merely by calling
    /// this method, but it cannot execute a component without going through
    /// it first.
    pub async fn execute_job(&self, job: &Job) -> Result<Vec<ComponentOutput>, WorkerError> {
        self.record_job_audit(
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
                self.record_job_audit(
                    job,
                    AuditEventKind::AuthorizationGranted { component_id: None },
                )
                .await?;
            }
            Err(error) => {
                self.record_job_audit(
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

        let binding = self.resolve_binding(job)?;

        match self.authorizer.authorize_binding(job, binding).await {
            Ok(()) => {
                self.record_job_audit(
                    job,
                    AuditEventKind::AuthorizationGranted {
                        component_id: Some(binding.id.clone()),
                    },
                )
                .await?;
            }
            Err(error) => {
                self.record_job_audit(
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

        let authorized = self.resolve_descriptor(job, binding).await?;
        let inputs = self.resolve_inputs(job, &authorized.descriptor).await?;
        let compiled = self.compile_component(job, binding, &authorized).await?;

        self.record_job_audit(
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
                &job.id,
                &job.binding_id,
                &binding.configuration,
                &inputs,
                &authorized.descriptor,
                &authorized.limits,
                &job.execution,
            )
            .await
        {
            Ok(outputs) => outputs,
            Err(failure) => {
                self.record_job_audit(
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

        validate_outputs(&authorized.descriptor, &authorized.limits, &outputs)?;

        self.record_job_audit(
            job,
            AuditEventKind::ComponentCompleted {
                component_id: binding.id.clone(),
                outputs: audit_outputs(&outputs),
            },
        )
        .await?;

        Ok(outputs)
    }

    /// Looks up the job's binding within the plan this executor was pinned
    /// to at assembly. An unknown binding id fails closed, structurally,
    /// before any artifact is touched.
    fn resolve_binding(&self, job: &Job) -> Result<&ComponentBinding, WorkerError> {
        self.plan
            .binding(&job.binding_id)
            .map_err(|error| WorkerError::Invalid(error.to_string()))
    }

    /// Retrieves and verifies the signed descriptor, then checks it fits
    /// within the binding's authority. The binding, not this descriptor,
    /// remains the authority: the descriptor is only ever checked to fit
    /// within it.
    async fn resolve_descriptor(
        &self,
        job: &Job,
        binding: &ComponentBinding,
    ) -> Result<AuthorizedComponent, WorkerError> {
        let descriptor_ref = job
            .component_descriptor()
            .map_err(|error| WorkerError::Invalid(error.to_string()))?;
        let descriptor_artifact = self
            .artifacts
            .resolve_signed(descriptor_ref)
            .await
            .map_err(|error| WorkerError::Artifact(error.to_string()))?;
        self.record_object_read(job, &descriptor_ref.object).await?;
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

        Ok(AuthorizedComponent {
            descriptor,
            component,
            wit_contract,
            limits,
        })
    }

    async fn resolve_inputs(
        &self,
        job: &Job,
        descriptor: &ComponentDescriptor,
    ) -> Result<Vec<ComponentInput>, WorkerError> {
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
        Ok(inputs)
    }

    async fn compile_component(
        &self,
        job: &Job,
        binding: &ComponentBinding,
        authorized: &AuthorizedComponent,
    ) -> Result<Arc<CompiledVactComponent>, WorkerError> {
        let cache_key = format!(
            "{}:{}",
            authorized.component.digest().hex(),
            authorized.wit_contract.digest().hex()
        );
        // The LRU metadata is shared by concurrent deliveries, but
        // compilation is not. Keep the synchronous lock around only the tiny
        // map mutation; independent cache misses may compile concurrently. A
        // second lookup resolves the benign race where two jobs compile the
        // same digest.
        let cached = self
            .compiled
            .lock()
            .map_err(|_| WorkerError::Compilation("component cache lock poisoned".into()))?
            .get(&cache_key);
        let (compiled, cache_hit) = if let Some(compiled) = cached {
            (compiled, true)
        } else {
            let candidate = self
                .engine
                .compile(
                    &authorized.descriptor,
                    &authorized.component,
                    &authorized.wit_contract,
                )
                .await
                .map_err(|error| WorkerError::Compilation(error.to_string()))?;
            let mut compiled_components = self
                .compiled
                .lock()
                .map_err(|_| WorkerError::Compilation("component cache lock poisoned".into()))?;
            if let Some(compiled) = compiled_components.get(&cache_key) {
                (compiled, true)
            } else {
                compiled_components.insert(
                    cache_key,
                    authorized.component.size_bytes(),
                    Arc::clone(&candidate),
                );
                (candidate, false)
            }
        };

        self.record_job_audit(
            job,
            if cache_hit {
                AuditEventKind::ComponentCacheHit {
                    component_id: binding.id.clone(),
                    digest: authorized.component.digest().clone(),
                }
            } else {
                AuditEventKind::ComponentCompiled {
                    component_id: binding.id.clone(),
                    digest: authorized.component.digest().clone(),
                }
            },
        )
        .await?;

        Ok(compiled)
    }

    async fn record_object_read(
        &self,
        job: &Job,
        object: &valle_core::objects::ObjectRef,
    ) -> Result<(), WorkerError> {
        self.record_job_audit(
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

    /// Records an audit event tied to one job. Exposed so a runner can audit
    /// steps it owns itself (result publication, job disposition) using the
    /// same worker identity and sequence counter as every event this
    /// executor records.
    pub async fn record_job_audit(
        &self,
        job: &Job,
        kind: AuditEventKind,
    ) -> Result<(), WorkerError> {
        self.record_event(Some(job), kind).await
    }

    /// Records a worker-lifecycle audit event with no associated job
    /// (started, stopped, heartbeat).
    pub async fn record_worker_audit(&self, kind: AuditEventKind) -> Result<(), WorkerError> {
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
            Err(error) if self.audit_failure_policy == AuditFailurePolicy::BestEffort => {
                tracing::warn!(event_id = %event.event_id, error = %error, "best-effort audit publication failed");
                Ok(())
            }
            Err(error) => Err(WorkerError::Audit(error.to_string())),
        }
    }
}

/// Shared by runners to audit the outputs they publish, using the same
/// shape the executor already used for `ComponentCompleted`.
pub(crate) fn audit_outputs(outputs: &[ComponentOutput]) -> Vec<AuditOutput> {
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
