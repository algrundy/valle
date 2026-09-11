//! Cross-lane tests: `Runner` dispatch, and behavior both `SystemRunner`
//! and `ServiceRunner` must preserve identically because they share one
//! `ComponentExecutor` and one delivery loop.

mod support;

use std::{collections::BTreeSet, sync::Arc};

use support::{
    Artifacts, AuditRecorder, BINDING_ID, Engine, FailingPublisher, NoWork, Publisher, QueuedWork,
    SERVICE_BINDING_ID, binding, capability_ungranted, descriptor, executor, job, object,
    service_binding, tram,
};
use valle_core::transport::{Delivery, FailureDisposition};
use vworker::{Runner, RunnerConfig, ServiceRunner, SystemRunner};

#[tokio::test]
async fn runner_system_variant_dispatches_to_the_system_runner() -> anyhow::Result<()> {
    let descriptor_object = object("descriptors/csv-to-json-0.1.0.json", "application/json")?;
    let descriptor = descriptor()?;
    let artifacts = Arc::new(Artifacts::new(descriptor_object, &descriptor));
    let audit = Arc::new(AuditRecorder::default());
    let executor = executor(
        tram(vec![binding()?])?,
        artifacts,
        Arc::new(Engine::default()),
        audit.clone(),
    )?;
    let runner = SystemRunner::new(
        RunnerConfig::default(),
        Arc::new(NoWork),
        Arc::new(Publisher::default()),
        executor,
    )?;

    // `NoWork::receive` immediately returns `None`, so the delivery loop
    // ends right away; a worker-started/stopped pair on the shared audit
    // sink proves `Runner::run` actually reached `SystemRunner::run`.
    Runner::System(Arc::new(runner)).run().await?;

    assert!(
        audit
            .any(|kind| matches!(kind, valle_core::audit::AuditEventKind::WorkerStarted))
            .await
    );
    assert!(
        audit
            .any(|kind| matches!(kind, valle_core::audit::AuditEventKind::WorkerStopped))
            .await
    );
    Ok(())
}

#[tokio::test]
async fn runner_service_variant_dispatches_to_the_service_runner() -> anyhow::Result<()> {
    let descriptor_object = object("descriptors/csv-to-json-0.1.0.json", "application/json")?;
    let descriptor = descriptor()?;
    let artifacts = Arc::new(Artifacts::new(descriptor_object, &descriptor));
    let audit = Arc::new(AuditRecorder::default());
    let plan = tram(vec![service_binding()?])?;
    let executor = executor(
        Arc::clone(&plan),
        artifacts,
        Arc::new(Engine::default()),
        audit.clone(),
    )?;
    let runner = ServiceRunner::new(
        RunnerConfig::default(),
        &plan,
        Arc::new(NoWork),
        Arc::new(Publisher::default()),
        executor,
    )?;

    Runner::Service(Arc::new(runner)).run().await?;

    assert!(
        audit
            .any(|kind| matches!(kind, valle_core::audit::AuditEventKind::WorkerStarted))
            .await
    );
    assert!(
        audit
            .any(|kind| matches!(kind, valle_core::audit::AuditEventKind::WorkerStopped))
            .await
    );
    Ok(())
}

#[tokio::test]
async fn system_runner_retries_a_retryable_failure_below_the_dead_letter_threshold()
-> anyhow::Result<()> {
    let descriptor_object = object("descriptors/csv-to-json-0.1.0.json", "application/json")?;
    let descriptor = descriptor()?;
    let artifacts = Arc::new(Artifacts::new(descriptor_object.clone(), &descriptor));
    let executor = executor(
        tram(vec![binding()?])?,
        artifacts,
        Arc::new(Engine::default()),
        Arc::new(AuditRecorder::default()),
    )?;
    // Publication always fails, which `WorkerError::retryable` reports as
    // retryable; below the dead-letter threshold this must be retried.
    let mut failing_job = job(BINDING_ID, descriptor_object)?;
    failing_job.attempt = 0;
    let work = Arc::new(QueuedWork::new(vec![Delivery {
        token: "delivery-1".into(),
        job: failing_job,
    }]));
    let runner = Arc::new(SystemRunner::new(
        RunnerConfig {
            dead_letter_after_attempt: 3,
            ..RunnerConfig::default()
        },
        Arc::clone(&work) as Arc<dyn valle_core::transport::WorkSource>,
        Arc::new(FailingPublisher),
        executor,
    )?);

    runner.run().await?;

    let failed = work.failed.lock().await;
    assert_eq!(failed.len(), 1);
    assert_eq!(failed[0].0, "delivery-1");
    assert_eq!(failed[0].1, FailureDisposition::Retry);
    assert!(work.acknowledged.lock().await.is_empty());
    Ok(())
}

#[tokio::test]
async fn system_runner_dead_letters_a_retryable_failure_at_the_dead_letter_threshold()
-> anyhow::Result<()> {
    let descriptor_object = object("descriptors/csv-to-json-0.1.0.json", "application/json")?;
    let descriptor = descriptor()?;
    let artifacts = Arc::new(Artifacts::new(descriptor_object.clone(), &descriptor));
    let executor = executor(
        tram(vec![binding()?])?,
        artifacts,
        Arc::new(Engine::default()),
        Arc::new(AuditRecorder::default()),
    )?;
    let mut failing_job = job(BINDING_ID, descriptor_object)?;
    // With `dead_letter_after_attempt: 3`, an attempt of 2 is the third try
    // (attempt + 1 == 3); it must dead-letter even though the failure is
    // retryable in isolation.
    failing_job.attempt = 2;
    let work = Arc::new(QueuedWork::new(vec![Delivery {
        token: "delivery-1".into(),
        job: failing_job,
    }]));
    let runner = Arc::new(SystemRunner::new(
        RunnerConfig {
            dead_letter_after_attempt: 3,
            ..RunnerConfig::default()
        },
        Arc::clone(&work) as Arc<dyn valle_core::transport::WorkSource>,
        Arc::new(FailingPublisher),
        executor,
    )?);

    runner.run().await?;

    let failed = work.failed.lock().await;
    assert_eq!(failed.len(), 1);
    assert_eq!(failed[0].1, FailureDisposition::DeadLetter);
    Ok(())
}

#[tokio::test]
async fn service_runner_preserves_the_same_retry_behavior() -> anyhow::Result<()> {
    let descriptor_object = object("descriptors/csv-to-json-0.1.0.json", "application/json")?;
    let descriptor = descriptor()?;
    let artifacts = Arc::new(Artifacts::new(descriptor_object.clone(), &descriptor));
    let plan = tram(vec![service_binding()?])?;
    let executor = executor(
        Arc::clone(&plan),
        artifacts,
        Arc::new(Engine::default()),
        Arc::new(AuditRecorder::default()),
    )?;
    let mut failing_job = job(SERVICE_BINDING_ID, descriptor_object)?;
    failing_job.attempt = 0;
    let work = Arc::new(QueuedWork::new(vec![Delivery {
        token: "delivery-1".into(),
        job: failing_job,
    }]));
    let runner = Arc::new(ServiceRunner::new(
        RunnerConfig {
            dead_letter_after_attempt: 3,
            ..RunnerConfig::default()
        },
        &plan,
        Arc::clone(&work) as Arc<dyn valle_core::transport::WorkSource>,
        Arc::new(FailingPublisher),
        executor,
    )?);

    runner.run().await?;

    let failed = work.failed.lock().await;
    assert_eq!(failed.len(), 1);
    assert_eq!(failed[0].1, FailureDisposition::Retry);
    Ok(())
}

#[tokio::test]
async fn both_lanes_fail_a_job_whose_descriptor_fails_signature_verification() -> anyhow::Result<()>
{
    // The `Artifacts` double rejects `resolve_signed` for any object other
    // than the one it was constructed with, standing in for a descriptor
    // that fails real signature verification. Both lanes call through the
    // identical `ComponentExecutor::resolve_descriptor` path, so both must
    // surface the same artifact error before ever reaching the engine.
    let expected_object = object("descriptors/csv-to-json-0.1.0.json", "application/json")?;
    let wrong_object = object("descriptors/tampered.json", "application/json")?;
    let descriptor = descriptor()?;

    let system_artifacts = Arc::new(Artifacts::new(expected_object.clone(), &descriptor));
    let system_executor = executor(
        tram(vec![binding()?])?,
        system_artifacts,
        Arc::new(Engine::default()),
        Arc::new(AuditRecorder::default()),
    )?;
    let system_runner = SystemRunner::new(
        RunnerConfig::default(),
        Arc::new(NoWork),
        Arc::new(Publisher::default()),
        system_executor,
    )?;
    let system_error = system_runner
        .process(&job(BINDING_ID, wrong_object.clone())?)
        .await
        .expect_err("tampered descriptor must be rejected by the system lane");
    assert!(matches!(system_error, vworker::WorkerError::Artifact(_)));

    let service_artifacts = Arc::new(Artifacts::new(expected_object, &descriptor));
    let plan = tram(vec![service_binding()?])?;
    let service_executor = executor(
        Arc::clone(&plan),
        service_artifacts,
        Arc::new(Engine::default()),
        Arc::new(AuditRecorder::default()),
    )?;
    let service_runner = ServiceRunner::new(
        RunnerConfig::default(),
        &plan,
        Arc::new(NoWork),
        Arc::new(Publisher::default()),
        service_executor,
    )?;
    let service_error = service_runner
        .process(&job(SERVICE_BINDING_ID, wrong_object)?)
        .await
        .expect_err("tampered descriptor must be rejected by the service lane");
    assert!(matches!(service_error, vworker::WorkerError::Artifact(_)));
    Ok(())
}

#[tokio::test]
async fn both_lanes_enforce_the_same_capability_and_limit_authority() -> anyhow::Result<()> {
    // Neither binding grants any host capability; a descriptor that
    // declares one must be rejected identically by both lanes, via the same
    // `ComponentBinding::authorize_descriptor` call.
    let descriptor_object = object("descriptors/csv-to-json-0.1.0.json", "application/json")?;
    let mut over_capable = descriptor()?;
    over_capable.required_capabilities = BTreeSet::from([capability_ungranted()]);

    let system_artifacts = Arc::new(Artifacts::new(descriptor_object.clone(), &over_capable));
    let system_executor = executor(
        tram(vec![binding()?])?,
        system_artifacts,
        Arc::new(Engine::default()),
        Arc::new(AuditRecorder::default()),
    )?;
    let system_runner = SystemRunner::new(
        RunnerConfig::default(),
        Arc::new(NoWork),
        Arc::new(Publisher::default()),
        system_executor,
    )?;
    let system_error = system_runner
        .process(&job(BINDING_ID, descriptor_object.clone())?)
        .await
        .expect_err("ungranted capability must be rejected by the system lane");
    assert!(system_error.to_string().contains("capability"));

    let service_artifacts = Arc::new(Artifacts::new(descriptor_object.clone(), &over_capable));
    let plan = tram(vec![service_binding()?])?;
    let service_executor = executor(
        Arc::clone(&plan),
        service_artifacts,
        Arc::new(Engine::default()),
        Arc::new(AuditRecorder::default()),
    )?;
    let service_runner = ServiceRunner::new(
        RunnerConfig::default(),
        &plan,
        Arc::new(NoWork),
        Arc::new(Publisher::default()),
        service_executor,
    )?;
    let service_error = service_runner
        .process(&job(SERVICE_BINDING_ID, descriptor_object)?)
        .await
        .expect_err("ungranted capability must be rejected by the service lane");
    assert!(service_error.to_string().contains("capability"));
    Ok(())
}
