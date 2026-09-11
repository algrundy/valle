//! Behavioral tests specific to `ServiceRunner`'s extra invariants: exactly
//! one service binding at construction, and every job pinned to it.

mod support;

use std::sync::Arc;

use support::{
    Artifacts, AuditRecorder, Engine, NoWork, Publisher, SERVICE_BINDING_ID, binding, descriptor,
    executor, job, object, service_binding, tram,
};
use vworker::{RunnerConfig, ServiceRunner, WorkerError};

#[tokio::test]
async fn service_runner_executes_a_job_targeting_its_one_binding() -> anyhow::Result<()> {
    let descriptor_object = object("descriptors/csv-to-json-0.1.0.json", "application/json")?;
    let descriptor = descriptor()?;
    let artifacts = Arc::new(Artifacts::new(descriptor_object.clone(), &descriptor));
    let publisher = Arc::new(Publisher::default());
    let audit = Arc::new(AuditRecorder::default());
    let plan = tram(vec![service_binding()?])?;
    let executor = executor(
        Arc::clone(&plan),
        artifacts,
        Arc::new(Engine::default()),
        audit,
    )?;
    let runner = ServiceRunner::new(
        RunnerConfig::default(),
        Arc::new(NoWork),
        publisher.clone(),
        executor,
    )?;

    runner
        .process(&job(SERVICE_BINDING_ID, descriptor_object)?)
        .await?;
    assert_eq!(publisher.0.lock().await.len(), 1);
    Ok(())
}


#[tokio::test]
async fn service_runner_rejects_a_job_targeting_another_binding() -> anyhow::Result<()> {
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
    let runner = ServiceRunner::new(
        RunnerConfig::default(),
        Arc::new(NoWork),
        Arc::new(Publisher::default()),
        executor,
    )?;

    let error = runner
        .process(&job("some-other-binding", descriptor_object)?)
        .await
        .expect_err("a job targeting a different binding must be rejected");
    assert!(
        matches!(error, WorkerError::Invalid(ref message) if message.contains("different binding"))
    );
    Ok(())
}
