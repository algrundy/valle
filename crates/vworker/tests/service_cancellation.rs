//! Cancellation and deadlines on the service lane.
//!
//! A cancelled or expired job must stop at the worker: it is never invoked if
//! the decision came first, and a running invocation is abandoned (its
//! connection closed, which is what makes a native service stop) rather than
//! waited out. Both outcomes are final, so the delivery is never retried.

mod support;

use std::{
    sync::{Arc, atomic::Ordering},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use async_trait::async_trait;
use support::{
    AuditRecorder, MockBehavior, MockNativeService, NoWork, ReferencePublisher,
    SERVICE_BINDING_ID, native_executor, service_binding, service_job, tram,
};
use valle_core::cancellation::{CancellationCause, JobCancellation};
use vworker::{
    RunnerConfig, ServiceRunner, WorkerError,
    adapters::nats::cancellations::JobCancellations,
};

/// A cancellation that is already recorded, arrives after a delay, or cannot
/// be read at all.
enum Scripted {
    Recorded,
    After(Duration),
    Unreadable,
    Never,
}

#[async_trait]
impl JobCancellations for Scripted {
    async fn check(&self, job_id: &str) -> anyhow::Result<Option<JobCancellation>> {
        match self {
            Self::Recorded => Ok(Some(record(job_id))),
            Self::Unreadable => anyhow::bail!("bucket unavailable"),
            _ => Ok(None),
        }
    }

    async fn wait(&self, job_id: &str) -> JobCancellation {
        match self {
            Self::After(delay) => {
                tokio::time::sleep(*delay).await;
                record(job_id)
            }
            _ => std::future::pending().await,
        }
    }
}

fn record(job_id: &str) -> JobCancellation {
    JobCancellation {
        schema_version: 1,
        job_id: job_id.to_owned(),
        cause: CancellationCause::Requested,
        requested_unix_ms: now_ms(),
    }
}

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_millis() as u64
}

async fn runner(
    behavior: MockBehavior,
    cancellations: Scripted,
) -> anyhow::Result<(MockNativeService, ServiceRunner)> {
    let service = MockNativeService::start(behavior).await?;
    let executor = native_executor(
        tram(vec![service_binding()?])?,
        service.base_url(),
        service.token_file(),
        Arc::new(AuditRecorder::default()),
    )
    .await?;
    let runner = ServiceRunner::new(
        RunnerConfig::default(),
        Arc::new(NoWork),
        Arc::new(ReferencePublisher::default()),
        executor,
    )?
    .with_cancellations(Arc::new(cancellations));
    Ok((service, runner))
}

async fn invoked(service: &MockNativeService) -> bool {
    service
        .recorded()
        .await
        .iter()
        .any(|request| request.path == "/v1/invoke")
}

#[tokio::test]
async fn a_cancellation_abandons_the_running_invocation() -> anyhow::Result<()> {
    // The binding allows 5 s; the cancellation arrives after 300 ms.
    let (service, runner) =
        runner(MockBehavior::Hang, Scripted::After(Duration::from_millis(300))).await?;
    let started = Instant::now();

    let error = runner
        .process(&service_job(SERVICE_BINDING_ID)?)
        .await
        .expect_err("a cancelled job must not succeed");

    assert!(matches!(error, WorkerError::Cancelled(_)), "{error}");
    assert!(!error.retryable(), "cancellation is final");
    assert!(error.to_string().starts_with(valle_core::cancellation::CANCELLED_REASON_PREFIX));
    assert!(started.elapsed() < Duration::from_secs(3), "{:?}", started.elapsed());
    // The service sees its connection close: that is its signal to stop.
    let deadline = Instant::now() + Duration::from_secs(2);
    while service.abandoned.load(Ordering::SeqCst) == 0 && Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(service.abandoned.load(Ordering::SeqCst), 1);
    Ok(())
}

#[tokio::test]
async fn an_already_cancelled_job_never_reaches_the_service() -> anyhow::Result<()> {
    let (service, runner) = runner(MockBehavior::Hang, Scripted::Recorded).await?;

    let error = runner
        .process(&service_job(SERVICE_BINDING_ID)?)
        .await
        .expect_err("a cancelled job must not run");

    assert!(matches!(error, WorkerError::Cancelled(_)), "{error}");
    assert!(!invoked(&service).await);
    Ok(())
}

#[tokio::test]
async fn unknown_cancellation_state_is_retried_rather_than_run() -> anyhow::Result<()> {
    let (service, runner) = runner(MockBehavior::Hang, Scripted::Unreadable).await?;

    let error = runner
        .process(&service_job(SERVICE_BINDING_ID)?)
        .await
        .expect_err("an unknown cancellation state must not run the job");

    assert!(error.retryable(), "{error}");
    assert!(!invoked(&service).await);
    Ok(())
}

#[tokio::test]
async fn a_job_past_its_deadline_is_never_invoked() -> anyhow::Result<()> {
    let (service, runner) = runner(MockBehavior::Hang, Scripted::Never).await?;
    let mut job = service_job(SERVICE_BINDING_ID)?;
    job.execution.deadline_unix_ms = Some(now_ms() - 1);

    let error = runner.process(&job).await.expect_err("expired work must not run");

    // Job authorization already refuses an expired deadline; the executor's
    // own check covers the gap between authorization and invocation.
    assert!(
        matches!(error, WorkerError::DeadlineExceeded(_) | WorkerError::Unauthorized(_)),
        "{error}"
    );
    assert!(!error.retryable());
    assert!(!invoked(&service).await);
    Ok(())
}

#[tokio::test]
async fn the_deadline_shortens_the_bindings_timeout_and_is_final() -> anyhow::Result<()> {
    let (service, runner) = runner(MockBehavior::Hang, Scripted::Never).await?;
    let mut job = service_job(SERVICE_BINDING_ID)?;
    job.execution.deadline_unix_ms = Some(now_ms() + 400);
    let started = Instant::now();

    let error = runner.process(&job).await.expect_err("a hung service must hit the deadline");

    assert!(matches!(error, WorkerError::DeadlineExceeded(_)), "{error}");
    assert!(!error.retryable(), "work past its deadline is not retried");
    assert!(started.elapsed() < Duration::from_secs(2), "{:?}", started.elapsed());
    assert!(invoked(&service).await);
    Ok(())
}
