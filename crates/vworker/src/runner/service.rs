use std::sync::Arc;

use async_trait::async_trait;
use valle_core::{
    components::ComponentType,
    jobs::Job,
    plans::{RuntimeLane, SystemRunnerPlan, TramPlan},
    transport::{ResultPublisher, WorkSource},
};

use crate::{
    HealthFile, WorkerError,
    adapters::RuntimeStatusPublisher,
    executor::ComponentExecutor,
    runner::common::{self, RunnerConfig, RunnerInternals},
};

/// Runs one resident service binding. A service runner is pinned, at
/// construction, to exactly one service binding in the plan; every job it
/// receives must target that same binding — the job is never allowed to
/// select a different one.
///
/// This first pass still consumes jobs one at a time through the same
/// delivery mechanics as `SystemRunner` and calls the same `process` ABI
/// through `ComponentExecutor`. Genuine residency (compile once, instantiate
/// once, handle repeated work) lands once the plan pins the service's
/// release — see the module-level notes on `ComponentExecutor`.
pub struct ServiceRunner {
    tram: Arc<TramPlan>,
    config: RunnerConfig,
    source: Arc<dyn WorkSource>,
    publisher: Arc<dyn ResultPublisher>,
    executor: Arc<ComponentExecutor>,
    binding_id: String,
    health: Option<Arc<HealthFile>>,
    runtime_status: Option<Arc<RuntimeStatusPublisher>>,
}

impl ServiceRunner {
    pub fn new(
        config: RunnerConfig,
        source: Arc<dyn WorkSource>,
        publisher: Arc<dyn ResultPublisher>,
        executor: Arc<ComponentExecutor>,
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
            tram,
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
        common::publish_outputs(&self.publisher, &self.executor, job, &outputs).await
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

    fn executor(&self) -> &Arc<ComponentExecutor> {
        &self.executor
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
