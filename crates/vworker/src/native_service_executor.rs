//! The service lane's executor.
//!
//! It is the counterpart to [`ComponentExecutor`](crate::executor::
//! ComponentExecutor) and preserves the same security order, with one step
//! replaced:
//!
//! ```text
//! validate job
//!   → authorize job
//!   → resolve binding from the pinned plan
//!   → authorize binding
//!   → require ComponentType::Service
//!   → invoke the authenticated localhost service      ← instead of Wasmtime
//!   → validate the returned object references
//!   → validate the emitted contracts against the binding
//!   → publish references
//! ```
//!
//! What it deliberately never does: resolve a WASM artifact, resolve a WIT
//! contract, or compile anything. The native image was authorized against the
//! binding and pinned by digest when Valled rendered the pod, so there is no
//! artifact left to fetch at job time — and reaching for one would reintroduce
//! the very resolution step the service lane exists to avoid.
//!
//! The binding remains the authority, exactly as in the component lane. A
//! service can return an object; it cannot return a *contract* the binding
//! does not grant, and it cannot return more bytes than the binding permits.

use std::{
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use valle_core::{
    audit::{
        AuditEvent, AuditEventKind, AuditFailurePolicy, AuditOutput, AuditSink, WorkerIdentity,
    },
    components::ComponentType,
    jobs::{Job, NativeServiceTarget},
    plans::{ComponentBinding, SystemRunnerPlan},
    policy::ExecutionAuthorizer,
    transport::PublishedOutput,
};

use crate::{WorkerError, adapters::NativeServiceClient};

/// Runs jobs against the resident native service in this pod.
pub struct NativeServiceExecutor {
    plan: Arc<SystemRunnerPlan>,
    client: Arc<NativeServiceClient>,
    authorizer: Arc<dyn ExecutionAuthorizer>,
    audit_sink: Arc<dyn AuditSink>,
    audit_failure_policy: AuditFailurePolicy,
    worker_identity: Arc<WorkerIdentity>,
    audit_sequence: AtomicU64,
}

impl std::fmt::Debug for NativeServiceExecutor {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("NativeServiceExecutor")
            .field("system_id", &self.plan.system_id)
            .field("tram_id", &self.plan.tram_id)
            .finish_non_exhaustive()
    }
}

impl NativeServiceExecutor {
    pub fn new(
        plan: Arc<SystemRunnerPlan>,
        client: Arc<NativeServiceClient>,
        authorizer: Arc<dyn ExecutionAuthorizer>,
        audit_sink: Arc<dyn AuditSink>,
        audit_failure_policy: AuditFailurePolicy,
        worker_identity: Arc<WorkerIdentity>,
    ) -> anyhow::Result<Self> {
        plan.validate()?;
        Ok(Self {
            plan,
            client,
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

    /// Runs one job through every security check and the localhost service.
    ///
    /// Publishing the outputs and acknowledging the delivery are the caller's
    /// responsibility, exactly as in the component lane: a runner is not
    /// secure merely by calling this, but it cannot reach the service without
    /// going through it first.
    pub async fn execute_job(&self, job: &Job) -> Result<Vec<PublishedOutput>, WorkerError> {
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

        let binding = self
            .plan
            .binding(&job.binding_id)
            .map_err(|error| WorkerError::Invalid(error.to_string()))?;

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

        // A non-service binding reaching this executor means the two lanes got
        // crossed during assembly. Failing here keeps that a startup-shaped
        // bug rather than a component quietly running without Wasmtime.
        if binding.component_type != ComponentType::Service {
            return Err(WorkerError::Invalid(format!(
                "binding `{}` is not a service binding",
                binding.id
            )));
        }

        // The job names its service; the binding authorizes it. A target for
        // another service — or another pinned version — was scheduled against
        // a different deployment and must not reach this pod's service.
        let target = job
            .native_service_target()
            .map_err(|error| WorkerError::Invalid(error.to_string()))?;
        if let Err(reason) = authorize_target(binding, target) {
            self.record_job_audit(
                job,
                AuditEventKind::AuthorizationDenied {
                    component_id: Some(binding.id.clone()),
                    reason: reason.clone(),
                },
            )
            .await?;
            return Err(WorkerError::Unauthorized(reason));
        }

        // A job may only carry contracts the binding accepts. The service
        // checks this again against its own plan; both checks are cheap, and
        // the worker's is the one that keeps an unauthorized job off the wire.
        for input in &job.inputs {
            if !binding.accepts.contains(&input.contract) {
                return Err(WorkerError::Invalid(format!(
                    "binding does not accept input contract {}",
                    input.contract.as_str()
                )));
            }
        }

        self.record_job_audit(
            job,
            AuditEventKind::ComponentStarted {
                component_id: binding.id.clone(),
            },
        )
        .await?;

        // The binding's ceiling, shortened to the job's own deadline. Work
        // whose deadline has passed is never started, and a failure at or
        // after the deadline is final: retrying it would only run late.
        let ceiling = Duration::from_millis(binding.limits.timeout_ms);
        let timeout = match job.execution.deadline_unix_ms {
            Some(deadline) => {
                let remaining = deadline.saturating_sub(now_unix_ms());
                if remaining == 0 {
                    return Err(WorkerError::DeadlineExceeded(
                        "the deadline passed before the service was invoked".into(),
                    ));
                }
                ceiling.min(Duration::from_millis(remaining))
            }
            None => ceiling,
        };
        let result = match self.client.invoke(job, timeout).await {
            Ok(result) => result,
            Err(error) => {
                let error = match job.execution.deadline_unix_ms {
                    Some(deadline) if now_unix_ms() >= deadline => {
                        WorkerError::DeadlineExceeded(error.to_string())
                    }
                    _ => error,
                };
                self.record_job_audit(
                    job,
                    AuditEventKind::ComponentFailed {
                        component_id: binding.id.clone(),
                        code: "native_service_invocation".into(),
                        retryable: error.retryable(),
                    },
                )
                .await?;
                return Err(error);
            }
        };

        validate_outputs(binding, &result.outputs)?;

        self.record_job_audit(
            job,
            AuditEventKind::ComponentCompleted {
                component_id: binding.id.clone(),
                outputs: audit_outputs(&result.outputs),
            },
        )
        .await?;

        Ok(result.outputs)
    }

    /// There is no engine to stop. The service beside us has its own
    /// `SIGTERM` drain, which Kubernetes delivers to both containers.
    pub async fn shutdown(&self) -> Result<(), WorkerError> {
        Ok(())
    }

    pub async fn record_job_audit(
        &self,
        job: &Job,
        kind: AuditEventKind,
    ) -> Result<(), WorkerError> {
        self.record_event(Some(job), kind).await
    }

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

fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as u64)
        .unwrap_or(0)
}

/// Confirms a job's native-service target is the service its binding pins.
///
/// The transform reference itself is validated structurally by the job and
/// forwarded unchanged; only the service can resolve and verify its bytes.
fn authorize_target(
    binding: &ComponentBinding,
    target: &NativeServiceTarget,
) -> Result<(), String> {
    if target.service_id != binding.component_id {
        return Err(format!(
            "job targets native service `{}`, but binding `{}` runs `{}`",
            target.service_id.as_str(),
            binding.id,
            binding.component_id.as_str()
        ));
    }
    if let Some(version) = &binding.version
        && *version != target.version
    {
        return Err(format!(
            "job targets `{}@{}`, but binding `{}` pins version `{}`",
            target.service_id.as_str(),
            target.version.as_str(),
            binding.id,
            version.as_str()
        ));
    }
    Ok(())
}

/// Checks what the service returned against the binding's authority.
///
/// The service already authorized the *work*; this authorizes the *answer*.
/// A compromised or merely buggy service must not be able to attribute an
/// object to a contract its binding never granted, because the contract is
/// what downstream systems subscribe on — emitting an ungranted one would let
/// a service inject work into a pipeline it was never wired into.
fn validate_outputs(
    binding: &ComponentBinding,
    outputs: &[PublishedOutput],
) -> Result<(), WorkerError> {
    let mut bytes = 0_u64;
    for output in outputs {
        if !binding.emits.contains(&output.contract) {
            return Err(WorkerError::Invalid(format!(
                "native service emitted undeclared contract {}",
                output.contract.as_str()
            )));
        }
        bytes = bytes
            .checked_add(output.object.size_bytes())
            .ok_or_else(|| WorkerError::Invalid("output byte count overflow".into()))?;
    }
    // The ceiling applies to the *referenced* total. The worker never holds
    // these bytes, but the binding's limit is a statement about how much data
    // one invocation may produce, not about where it is buffered.
    if bytes > binding.limits.maximum_output_bytes {
        return Err(WorkerError::Invalid(format!(
            "native service output references {bytes} bytes, exceeding the {}-byte invocation limit",
            binding.limits.maximum_output_bytes
        )));
    }
    Ok(())
}

fn audit_outputs(outputs: &[PublishedOutput]) -> Vec<AuditOutput> {
    outputs
        .iter()
        .map(|output| AuditOutput {
            contract: output.contract.clone(),
            size_bytes: output.object.size_bytes(),
            emitted_records: output.emitted_records,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;
    use valle_core::{
        components::ContractId,
        jobs::InvocationLimits,
        objects::{ContentDigest, ObjectRef},
    };

    fn contract(name: &str) -> ContractId {
        ContractId::declared(name).unwrap()
    }

    fn object(size_bytes: u64) -> ObjectRef {
        ObjectRef::immutable(
            "primary",
            "valle-results",
            "services/reader/page-1",
            ContentDigest::blake3("a".repeat(64)).unwrap(),
            size_bytes,
            "application/octet-stream",
        )
        .unwrap()
    }

    fn binding(maximum_output_bytes: u64) -> ComponentBinding {
        ComponentBinding {
            id: "reader".into(),
            component_type: ComponentType::Service,
            component_id: valle_core::components::ComponentId::declared("vreader").unwrap(),
            version: None,
            configuration: Default::default(),
            accepts: BTreeSet::from([contract("document")]),
            emits: BTreeSet::from([contract("document")]),
            capabilities: BTreeSet::new(),
            limits: InvocationLimits {
                maximum_memory_bytes: 1,
                maximum_fuel: 1,
                timeout_ms: 1_000,
                maximum_output_bytes,
            },
        }
    }

    fn output(contract_name: &str, size_bytes: u64) -> PublishedOutput {
        PublishedOutput {
            contract: contract(contract_name),
            object: object(size_bytes),
            emitted_records: 3,
        }
    }

    #[test]
    fn a_granted_contract_within_the_ceiling_is_accepted() {
        validate_outputs(&binding(1024), &[output("document", 512)]).unwrap();
        validate_outputs(&binding(1024), &[]).unwrap();
    }

    #[test]
    fn a_service_cannot_attribute_an_object_to_an_ungranted_contract() {
        let error = validate_outputs(&binding(1024), &[output("fact-candidate", 1)])
            .unwrap_err()
            .to_string();
        assert!(error.contains("undeclared contract"), "{error}");
    }

    #[test]
    fn the_binding_ceiling_applies_to_the_referenced_total_not_one_object() {
        // Neither object alone exceeds the limit; together they do.
        let error = validate_outputs(
            &binding(1024),
            &[output("document", 600), output("document", 600)],
        )
        .unwrap_err()
        .to_string();
        assert!(error.contains("exceeding"), "{error}");
    }

    #[test]
    fn an_overflowing_total_is_refused_rather_than_wrapping() {
        let error = validate_outputs(
            &binding(u64::MAX),
            &[output("document", u64::MAX), output("document", 1)],
        )
        .unwrap_err()
        .to_string();
        assert!(error.contains("overflow"), "{error}");
    }

    #[test]
    fn audit_records_the_referenced_size_rather_than_a_buffered_one() {
        let recorded = audit_outputs(&[output("document", 4096)]);
        assert_eq!(recorded.len(), 1);
        assert_eq!(recorded[0].size_bytes, 4096);
        assert_eq!(recorded[0].emitted_records, 3);
    }
}
