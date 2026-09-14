//! Cross-lane tests: `Runner` dispatch, and the delivery-loop behavior both
//! lanes preserve identically because they share one loop.
//!
//! The two lanes no longer share an executor. Authority checks that belong to
//! the component lane's descriptor resolution — signature verification,
//! capability subsetting — are tested here for the system lane only; the
//! service lane has no descriptor to resolve, and its equivalent binding
//! checks live in `service_runner.rs`.

mod support;

use std::{collections::BTreeSet, sync::Arc};

use support::{
    Artifacts, AuditRecorder, BINDING_ID, Engine, FailingPublisher, MockBehavior,
    MockNativeService, NoWork, Publisher, QueuedWork, ReferencePublisher, binding,
    capability_ungranted, descriptor, executor, job, native_executor, object, service_binding,
    tram,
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
    let service = MockNativeService::start(MockBehavior::ok("{}")).await?;
    let audit = Arc::new(AuditRecorder::default());
    let executor = native_executor(
        tram(vec![service_binding()?])?,
        service.base_url(),
        service.token_file(),
        audit.clone(),
    )
    .await?;
    let runner = ServiceRunner::new(
        RunnerConfig::default(),
        Arc::new(NoWork),
        Arc::new(ReferencePublisher::default()),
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
async fn the_component_lane_fails_a_job_whose_descriptor_fails_signature_verification()
-> anyhow::Result<()> {
    // The `Artifacts` double rejects `resolve_signed` for any object other
    // than the one it was constructed with, standing in for a descriptor that
    // fails real signature verification.
    //
    // This is a component-lane concern only. The service lane resolves no
    // descriptor at all: its native image was authorized against the binding
    // and pinned by digest when Valled rendered the pod, so there is nothing
    // left to verify at job time.
    let expected_object = object("descriptors/csv-to-json-0.1.0.json", "application/json")?;
    let wrong_object = object("descriptors/tampered.json", "application/json")?;
    let descriptor = descriptor()?;

    let artifacts = Arc::new(Artifacts::new(expected_object, &descriptor));
    let executor = executor(
        tram(vec![binding()?])?,
        artifacts,
        Arc::new(Engine::default()),
        Arc::new(AuditRecorder::default()),
    )?;
    let runner = SystemRunner::new(
        RunnerConfig::default(),
        Arc::new(NoWork),
        Arc::new(Publisher::default()),
        executor,
    )?;

    let error = runner
        .process(&job(BINDING_ID, wrong_object)?)
        .await
        .expect_err("a tampered descriptor must be rejected");
    assert!(matches!(error, vworker::WorkerError::Artifact(_)));
    Ok(())
}

#[tokio::test]
async fn the_component_lane_enforces_the_bindings_capability_authority() -> anyhow::Result<()> {
    // The binding grants no host capability; a descriptor that declares one
    // must be rejected by `ComponentBinding::authorize_descriptor`.
    //
    // The service lane's equivalent — a binding's `accepts` and `emits`, and
    // its output ceiling — is enforced in `service_runner.rs`, because a
    // native service declares no capabilities to subset.
    let descriptor_object = object("descriptors/csv-to-json-0.1.0.json", "application/json")?;
    let mut over_capable = descriptor()?;
    over_capable.required_capabilities = BTreeSet::from([capability_ungranted()]);

    let artifacts = Arc::new(Artifacts::new(descriptor_object.clone(), &over_capable));
    let executor = executor(
        tram(vec![binding()?])?,
        artifacts,
        Arc::new(Engine::default()),
        Arc::new(AuditRecorder::default()),
    )?;
    let runner = SystemRunner::new(
        RunnerConfig::default(),
        Arc::new(NoWork),
        Arc::new(Publisher::default()),
        executor,
    )?;

    let error = runner
        .process(&job(BINDING_ID, descriptor_object)?)
        .await
        .expect_err("an ungranted capability must be rejected");
    assert!(error.to_string().contains("capability"));
    Ok(())
}
