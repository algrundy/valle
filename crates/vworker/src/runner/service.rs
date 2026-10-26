use std::sync::Arc;

use async_trait::async_trait;
use valle_core::{
    components::ComponentType,
    jobs::Job,
    plans::RuntimeLane,
    transport::{PublishedResultPublisher, WorkSource},
};

use crate::{
    HealthFile, NativeServiceExecutor, WorkerError,
    adapters::{
        RuntimeStatusPublisher,
        nats::cancellations::{JobCancellations, NoCancellations},
    },
    runner::common::{self, RunnerConfig, RunnerInternals},
};

/// Runs one resident service binding. A service runner is pinned, at
/// construction, to exactly one service binding in the plan; every job it
/// receives must target that same binding — the job is never allowed to
/// select a different one.
///
/// Delivery mechanics — NATS receive/ack/fail, concurrency, retry,
/// dead-lettering, heartbeat — are identical to `SystemRunner`'s. What differs
/// is everything below `handle_job`: work goes to the authenticated localhost
/// service beside this process rather than to Wasmtime, and the references it
/// returns are published as they are rather than materialized.
pub struct ServiceRunner {
    config: RunnerConfig,
    source: Arc<dyn WorkSource>,
    publisher: Arc<dyn PublishedResultPublisher>,
    executor: Arc<NativeServiceExecutor>,
    binding_id: String,
    health: Option<Arc<HealthFile>>,
    runtime_status: Option<Arc<RuntimeStatusPublisher>>,
    cancellations: Arc<dyn JobCancellations>,
}

impl ServiceRunner {
    pub fn new(
        config: RunnerConfig,
        source: Arc<dyn WorkSource>,
        publisher: Arc<dyn PublishedResultPublisher>,
        executor: Arc<NativeServiceExecutor>,
    ) -> anyhow::Result<Self> {
        config.validate()?;

        let tram = Arc::clone(executor.plan());
        anyhow::ensure!(
            tram.runtime_lane()? == RuntimeLane::Service,
            "service runner received a non-service tram plan"
        );

        let binding = tram
            .bindings
            .first()
            .ok_or_else(|| anyhow::anyhow!("service tram contains no binding"))?
            .clone();

        anyhow::ensure!(
            binding.component_type == ComponentType::Service,
            "service runner received a non-service binding"
        );
        Ok(Self {
            config,
            source,
            publisher,
            executor,
            binding_id: binding.id.clone(),
            health: None,
            runtime_status: None,
            cancellations: Arc::new(NoCancellations),
        })
    }

    /// Lets Valled stop a job before or while it runs.
    pub fn with_cancellations(mut self, cancellations: Arc<dyn JobCancellations>) -> Self {
        self.cancellations = cancellations;
        self
    }

    pub fn with_health(mut self, health: Arc<HealthFile>) -> Self {
        self.health = Some(health);
        self
    }

    pub fn with_runtime_status(mut self, runtime_status: Arc<RuntimeStatusPublisher>) -> Self {
        self.runtime_status = Some(runtime_status);
        self
    }

    pub async fn run(self: Arc<Self>) -> anyhow::Result<()> {
        common::run(self).await
    }

    pub fn binding_id(&self) -> &str {
        &self.binding_id
    }

    pub async fn process(&self, job: &Job) -> Result<(), WorkerError> {
        if job.binding_id != self.binding_id {
            return Err(WorkerError::Invalid(
                "service job targets a different binding".into(),
            ));
        }

        // A redelivered or late-starting job that was already cancelled never
        // reaches the service. Not knowing is not permission: if the record
        // cannot be read, the delivery is retried rather than run.
        let recorded = self
            .cancellations
            .check(&job.id)
            .await
            .map_err(|error| WorkerError::Execution {
                message: format!("cancellation state is unavailable: {error}"),
                retryable: true,
            })?;
        if let Some(cancellation) = recorded {
            return Err(cancelled(&cancellation));
        }

        // Dropping the execution future abandons the HTTP request; the
        // service sees its connection close and stops its own work (Vrf kills
        // and reaps its capture worker before releasing the receiver).
        let outputs = tokio::select! {
            cancellation = self.cancellations.wait(&job.id) => {
                let error = cancelled(&cancellation);
                let _ = common::RunnerLifecycle::record_job_audit(
                    self.executor.as_ref(),
                    job,
                    valle_core::audit::AuditEventKind::ComponentFailed {
                        component_id: self.binding_id.clone(),
                        code: "cancelled".into(),
                        retryable: false,
                    },
                )
                .await;
                return Err(error);
            }
            result = self.executor.execute_job(job) => result?,
        };
        common::publish_references(&self.publisher, self.executor.as_ref(), job, &outputs).await
    }
}

fn cancelled(cancellation: &valle_core::cancellation::JobCancellation) -> WorkerError {
    WorkerError::Cancelled(match cancellation.cause {
        valle_core::cancellation::CancellationCause::Requested => "requested by an operator".into(),
        valle_core::cancellation::CancellationCause::Deadline => "the owning mission's deadline passed".into(),
    })
}

#[async_trait]
impl RunnerInternals for ServiceRunner {
    fn config(&self) -> &RunnerConfig {
        &self.config
    }

    fn source(&self) -> &Arc<dyn WorkSource> {
        &self.source
    }

    fn lifecycle(&self) -> &dyn common::RunnerLifecycle {
        self.executor.as_ref()
    }

    fn health(&self) -> Option<&Arc<HealthFile>> {
        self.health.as_ref()
    }

    fn runtime_status(&self) -> Option<&Arc<RuntimeStatusPublisher>> {
        self.runtime_status.as_ref()
    }

    async fn handle_job(&self, job: &Job) -> Result<(), WorkerError> {
        self.process(job).await
    }
}
