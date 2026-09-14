use std::{sync::Arc, time::Duration};

use async_trait::async_trait;
use tokio::task::JoinSet;
use valle_core::{
    audit::{AuditEventKind, JobDisposition},
    jobs::Job,
    runtime::ComponentOutput,
    runtime_status::RuntimeEventKind,
    transport::{
        Delivery, FailureDisposition, PublishedOutput, PublishedResultPublisher, ResultPublisher,
        WorkSource,
    },
};

use crate::{
    HealthFile, NativeServiceExecutor, WorkerError, adapters::RuntimeStatusPublisher,
    executor::ComponentExecutor,
};

#[derive(Debug, Clone)]
pub struct RunnerConfig {
    pub dead_letter_after_attempt: u32,
    pub heartbeat_interval: Duration,
    pub maximum_concurrency: usize,
}

impl Default for RunnerConfig {
    fn default() -> Self {
        Self {
            dead_letter_after_attempt: 3,
            heartbeat_interval: Duration::from_secs(30),
            maximum_concurrency: 1,
        }
    }
}

impl RunnerConfig {
    pub(crate) fn validate(&self) -> anyhow::Result<()> {
        anyhow::ensure!(
            self.dead_letter_after_attempt > 0,
            "dead-letter attempt must be positive"
        );
        anyhow::ensure!(
            !self.heartbeat_interval.is_zero(),
            "runner heartbeat interval must be positive"
        );
        anyhow::ensure!(
            self.maximum_concurrency > 0,
            "runner concurrency must be positive"
        );
        Ok(())
    }
}

/// The three things the shared delivery loop needs from an executor, and
/// nothing else.
///
/// The loop audits a worker's lifecycle, audits each job's disposition, and
/// stops the executor on the way out. None of that is specific to Wasmtime, so
/// naming a concrete `ComponentExecutor` here would have forced the service
/// lane to construct an engine it never calls. Keeping the trait this narrow
/// is what lets both lanes share one loop without sharing a runtime.
#[async_trait]
pub(crate) trait RunnerLifecycle: Send + Sync + 'static {
    async fn shutdown(&self) -> Result<(), WorkerError>;
    async fn record_worker_audit(&self, event: AuditEventKind) -> Result<(), WorkerError>;
    async fn record_job_audit(&self, job: &Job, event: AuditEventKind) -> Result<(), WorkerError>;
}

#[async_trait]
impl RunnerLifecycle for ComponentExecutor {
    async fn shutdown(&self) -> Result<(), WorkerError> {
        ComponentExecutor::shutdown(self).await
    }

    async fn record_worker_audit(&self, event: AuditEventKind) -> Result<(), WorkerError> {
        ComponentExecutor::record_worker_audit(self, event).await
    }

    async fn record_job_audit(&self, job: &Job, event: AuditEventKind) -> Result<(), WorkerError> {
        ComponentExecutor::record_job_audit(self, job, event).await
    }
}

#[async_trait]
impl RunnerLifecycle for NativeServiceExecutor {
    async fn shutdown(&self) -> Result<(), WorkerError> {
        NativeServiceExecutor::shutdown(self).await
    }

    async fn record_worker_audit(&self, event: AuditEventKind) -> Result<(), WorkerError> {
        NativeServiceExecutor::record_worker_audit(self, event).await
    }

    async fn record_job_audit(&self, job: &Job, event: AuditEventKind) -> Result<(), WorkerError> {
        NativeServiceExecutor::record_job_audit(self, job, event).await
    }
}

/// Accessors every runner lane exposes so the delivery loop, health
/// reporting, and audit plumbing below are implemented exactly once. Lanes
/// differ only in `handle_job`: the system runner runs any bound job through
/// Wasmtime; the service runner pins every job to its one resident binding and
/// calls the native service beside it.
#[async_trait]
pub(crate) trait RunnerInternals: Send + Sync + 'static {
    fn config(&self) -> &RunnerConfig;
    fn source(&self) -> &Arc<dyn WorkSource>;
    fn lifecycle(&self) -> &dyn RunnerLifecycle;
    fn health(&self) -> Option<&Arc<HealthFile>>;
    fn runtime_status(&self) -> Option<&Arc<RuntimeStatusPublisher>>;

    async fn handle_job(&self, job: &Job) -> Result<(), WorkerError>;
}

/// Materializes component bytes, publishes the references, and records
/// `ResultPublished` — in that order, which is the order the component lane
/// needs: nothing is announced before it is durable.
pub(crate) async fn publish_outputs(
    publisher: &Arc<dyn ResultPublisher>,
    lifecycle: &dyn RunnerLifecycle,
    job: &Job,
    outputs: &[ComponentOutput],
) -> Result<(), WorkerError> {
    publisher
        .publish(job, outputs)
        .await
        .map_err(|error| WorkerError::Publication(error.to_string()))?;
    lifecycle
        .record_job_audit(
            job,
            AuditEventKind::ResultPublished {
                outputs: crate::executor::audit_outputs(outputs),
            },
        )
        .await
}

/// Publishes references a native service already made durable, then records
/// `ResultPublished`.
///
/// The service lane has nothing to materialize: the bytes were written by the
/// service, and downloading them here only to upload them again would produce
/// a second object saying the same thing.
pub(crate) async fn publish_references(
    publisher: &Arc<dyn PublishedResultPublisher>,
    lifecycle: &dyn RunnerLifecycle,
    job: &Job,
    outputs: &[PublishedOutput],
) -> Result<(), WorkerError> {
    publisher
        .publish_references(job, outputs)
        .await
        .map_err(|error| WorkerError::Publication(error.to_string()))?;
    lifecycle
        .record_job_audit(
            job,
            AuditEventKind::ResultPublished {
                outputs: outputs
                    .iter()
                    .map(|output| valle_core::audit::AuditOutput {
                        contract: output.contract.clone(),
                        size_bytes: output.object.size_bytes(),
                        emitted_records: output.emitted_records,
                    })
                    .collect(),
            },
        )
        .await
}

pub(crate) async fn run<R: RunnerInternals>(runner: Arc<R>) -> anyhow::Result<()> {
    publish_runtime_status(&*runner, RuntimeEventKind::Started).await?;
    runner
        .lifecycle()
        .record_worker_audit(AuditEventKind::WorkerStarted)
        .await?;
    mark_healthy(&*runner).await?;
    publish_runtime_status(&*runner, RuntimeEventKind::Ready).await?;

    match run_loop(&runner).await {
        Ok(()) => {
            runner.lifecycle().shutdown().await?;
            runner
                .lifecycle()
                .record_worker_audit(AuditEventKind::WorkerStopped)
                .await?;
            if let Some(health) = runner.health() {
                health.mark_stopped().await?;
            }
            publish_runtime_status(&*runner, RuntimeEventKind::Stopped).await?;
            Ok(())
        }
        Err(error) => {
            let _ = runner.lifecycle().shutdown().await;
            // Best-effort: the process is exiting on a fatal error either
            // way, and a publication failure here must not mask the
            // original failure.
            let _ = publish_runtime_status(
                &*runner,
                RuntimeEventKind::Failed {
                    reason: error.to_string(),
                    retryable: false,
                },
            )
            .await;
            Err(error)
        }
    }
}

async fn run_loop<R: RunnerInternals>(runner: &Arc<R>) -> anyhow::Result<()> {
    let mut heartbeat = tokio::time::interval(runner.config().heartbeat_interval);
    heartbeat.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    heartbeat.tick().await;
    let maximum_concurrency = runner.config().maximum_concurrency;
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
                tracing::info!("runner shutdown requested");
                publish_runtime_status(&**runner, RuntimeEventKind::Stopping).await?;
                break;
            }
            _ = heartbeat.tick() => {
                runner.lifecycle().record_worker_audit(AuditEventKind::WorkerHeartbeat).await?;
                publish_runtime_status(&**runner, RuntimeEventKind::Heartbeat).await?;
                mark_healthy(&**runner).await?;
            }
            completed = tasks.join_next(), if !tasks.is_empty() => {
                if let Some(completed) = completed {
                    completed??;
                }
            }
            delivery = runner.source().receive() => {
                let Some(delivery) = delivery? else { break; };
                let runner = Arc::clone(runner);
                tasks.spawn(async move { process_delivery(&*runner, delivery).await });
            }
        }
    }

    while !tasks.is_empty() {
        join_task(&mut tasks).await?;
    }
    Ok(())
}

async fn process_delivery<R: RunnerInternals>(
    runner: &R,
    delivery: Delivery,
) -> anyhow::Result<()> {
    match runner.handle_job(&delivery.job).await {
        Ok(()) => {
            if let Err(error) = runner
                .lifecycle()
                .record_job_audit(
                    &delivery.job,
                    AuditEventKind::JobFinished {
                        disposition: JobDisposition::Acknowledged,
                    },
                )
                .await
            {
                runner
                    .source()
                    .fail(
                        &delivery.token,
                        FailureDisposition::Retry,
                        &error.to_string(),
                    )
                    .await?;
                return Ok(());
            }
            runner.source().acknowledge(&delivery.token).await?;
        }
        Err(error) => {
            let disposition = if !error.retryable()
                || delivery.job.attempt.saturating_add(1)
                    >= runner.config().dead_letter_after_attempt
            {
                FailureDisposition::DeadLetter
            } else {
                FailureDisposition::Retry
            };
            let audit_disposition = match disposition {
                FailureDisposition::Retry => JobDisposition::Retry,
                FailureDisposition::DeadLetter => JobDisposition::DeadLetter,
            };
            let _audit_result = runner
                .lifecycle()
                .record_job_audit(
                    &delivery.job,
                    AuditEventKind::JobFinished {
                        disposition: audit_disposition,
                    },
                )
                .await;
            runner
                .source()
                .fail(&delivery.token, disposition, &error.to_string())
                .await?;
        }
    }
    mark_healthy(runner).await?;
    Ok(())
}

async fn mark_healthy<R: RunnerInternals>(runner: &R) -> anyhow::Result<()> {
    if let Some(health) = runner.health() {
        health.mark_healthy().await?;
    }
    Ok(())
}

async fn publish_runtime_status<R: RunnerInternals>(
    runner: &R,
    event: RuntimeEventKind,
) -> anyhow::Result<()> {
    if let Some(publisher) = runner.runtime_status() {
        publisher.publish(event).await?;
    }
    Ok(())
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
