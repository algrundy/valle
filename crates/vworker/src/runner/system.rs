use std::sync::Arc;

use async_trait::async_trait;
use valle_core::{
    jobs::Job,
    transport::{ResultPublisher, WorkSource},
};

use crate::{
    HealthFile, WorkerError,
    adapters::RuntimeStatusPublisher,
    executor::ComponentExecutor,
    runner::common::{self, RunnerConfig, RunnerInternals},
};

/// Runs the pooled ECS system lane: any number of non-service bindings,
/// each job resolved against the plan and executed through the shared
/// `ComponentExecutor`. Delivery mechanics (NATS receive/ack/fail,
/// concurrency, retry, dead-lettering, heartbeat) are identical to the
/// service lane; only `process` differs.
pub struct SystemRunner {
    config: RunnerConfig,
    source: Arc<dyn WorkSource>,
    publisher: Arc<dyn ResultPublisher>,
    executor: Arc<ComponentExecutor>,
    health: Option<Arc<HealthFile>>,
    runtime_status: Option<Arc<RuntimeStatusPublisher>>,
}

impl SystemRunner {
    pub fn new(
        config: RunnerConfig,
        source: Arc<dyn WorkSource>,
        publisher: Arc<dyn ResultPublisher>,
        executor: Arc<ComponentExecutor>,
    ) -> anyhow::Result<Self> {
        config.validate()?;
        Ok(Self {
            config,
            source,
            publisher,
            executor,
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

    pub async fn process(&self, job: &Job) -> Result<(), WorkerError> {
        let outputs = self.executor.execute_job(job).await?;
        common::publish_outputs(&self.publisher, self.executor.as_ref(), job, &outputs).await
    }
}

#[async_trait]
impl RunnerInternals for SystemRunner {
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
