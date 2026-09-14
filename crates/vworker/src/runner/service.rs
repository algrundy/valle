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
    adapters::RuntimeStatusPublisher,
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
        })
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

        let outputs = self.executor.execute_job(job).await?;
        common::publish_references(&self.publisher, self.executor.as_ref(), job, &outputs).await
    }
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
