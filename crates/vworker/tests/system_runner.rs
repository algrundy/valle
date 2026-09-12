//! Behavioral tests for `SystemRunner` and the `ComponentExecutor` it
//! drives. These mirror the checks the pre-split `Worker` had, proving the
//! split did not change observable behavior: validation order, caching,
//! and audit trail are identical to before.

mod support;

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

use support::{
    Artifacts, AuditRecorder, BINDING_ID, Engine, NoWork, Publisher, binding, capability_ungranted,
    descriptor, executor, executor_with_policy, job, object, tram,
};
use valle_core::{
    audit::{AuditEventKind, AuditFailurePolicy},
    components::{ComponentId, ComponentVersion, ContractId},
};
use vworker::{RunnerConfig, SystemRunner};

fn system_runner(
    tram_plan: Arc<valle_core::plans::TramPlan>,
    artifacts: Arc<Artifacts>,
    engine: Arc<Engine>,
    publisher: Arc<Publisher>,
    audit: Arc<AuditRecorder>,
) -> anyhow::Result<SystemRunner> {
    let executor = executor(tram_plan, artifacts, engine, audit)?;
    SystemRunner::new(
        RunnerConfig::default(),
        Arc::new(NoWork),
        publisher,
        executor,
    )
}

#[tokio::test]
async fn executes_one_job_and_publishes_typed_output() -> anyhow::Result<()> {
    let descriptor_object = object("descriptors/csv-to-json-0.1.0.json", "application/json")?;
    let descriptor = descriptor()?;
    let artifacts = Arc::new(Artifacts::new(descriptor_object.clone(), &descriptor));
    let publisher = Arc::new(Publisher::default());
    let audit = Arc::new(AuditRecorder::default());
    let runner = system_runner(
        tram(vec![binding()?])?,
        artifacts,
        Arc::new(Engine::default()),
        publisher.clone(),
        audit.clone(),
    )?;

    runner.process(&job(BINDING_ID, descriptor_object)?).await?;
    let outputs = publisher.0.lock().await;
    assert_eq!(outputs.len(), 1);
    assert_eq!(outputs[0].contract.as_str(), "records.csv.json");
    assert_eq!(outputs[0].emitted_records, 1);
    assert!(
        audit
            .any(|kind| matches!(kind, AuditEventKind::ComponentCompleted { .. }))
            .await
    );
    assert!(
        audit
            .any(|kind| matches!(kind, AuditEventKind::ResultPublished { .. }))
            .await
    );
    Ok(())
}

#[tokio::test]
async fn passes_only_the_configuration_pinned_to_the_binding() -> anyhow::Result<()> {
    let descriptor_object = object("descriptors/csv-to-json-0.1.0.json", "application/json")?;
    let descriptor = descriptor()?;
    let artifacts = Arc::new(Artifacts::new(descriptor_object.clone(), &descriptor));
    let engine = Arc::new(Engine::default());
    let mut configured_binding = binding()?;
    configured_binding.configuration = BTreeMap::from([
        ("delimiter".into(), "|".into()),
        ("strict".into(), "true".into()),
    ]);
    let runner = system_runner(
        tram(vec![configured_binding])?,
        artifacts,
        Arc::clone(&engine),
        Arc::new(Publisher::default()),
        Arc::new(AuditRecorder::default()),
    )?;

    runner.process(&job(BINDING_ID, descriptor_object)?).await?;

    assert_eq!(
        engine.configurations.lock().await.as_slice(),
        &[BTreeMap::from([
            ("delimiter".into(), "|".into()),
            ("strict".into(), "true".into()),
        ])]
    );
    Ok(())
}

#[tokio::test]
async fn second_execution_of_the_same_artifact_reports_a_component_cache_hit() -> anyhow::Result<()>
{
    let descriptor_object = object("descriptors/csv-to-json-0.1.0.json", "application/json")?;
    let descriptor = descriptor()?;
    let artifacts = Arc::new(Artifacts::new(descriptor_object.clone(), &descriptor));
    let audit = Arc::new(AuditRecorder::default());
    let engine = Arc::new(Engine::default());
    let runner = system_runner(
        tram(vec![binding()?])?,
        artifacts,
        Arc::clone(&engine),
        Arc::new(Publisher::default()),
        audit.clone(),
    )?;
    runner
        .process(&job(BINDING_ID, descriptor_object.clone())?)
        .await?;
    runner.process(&job(BINDING_ID, descriptor_object)?).await?;
    assert!(
        audit
            .any(|kind| matches!(kind, AuditEventKind::ComponentCacheHit { .. }))
            .await
    );
    // The LRU cache, not the engine, is why the second job is cheap: the
    // underlying Wasmtime compile only ever runs once for this digest.
    use std::sync::atomic::Ordering;
    assert_eq!(engine.compiled.load(Ordering::Relaxed), 1);
    assert_eq!(engine.executed.load(Ordering::Relaxed), 2);
    Ok(())
}

#[tokio::test]
async fn required_audit_failure_stops_processing() -> anyhow::Result<()> {
    let descriptor_object = object("descriptors/csv-to-json-0.1.0.json", "application/json")?;
    let descriptor = descriptor()?;
    let artifacts = Arc::new(Artifacts::new(descriptor_object.clone(), &descriptor));
    let runner = system_runner(
        tram(vec![binding()?])?,
        artifacts,
        Arc::new(Engine::default()),
        Arc::new(Publisher::default()),
        Arc::new(AuditRecorder {
            events: Default::default(),
            fail: true,
        }),
    )?;
    let error = runner
        .process(&job(BINDING_ID, descriptor_object)?)
        .await
        .expect_err("audit must fail");
    assert!(error.retryable());
    assert!(error.to_string().contains("required audit"));
    Ok(())
}

#[tokio::test]
async fn best_effort_audit_failure_does_not_stop_processing() -> anyhow::Result<()> {
    let descriptor_object = object("descriptors/csv-to-json-0.1.0.json", "application/json")?;
    let descriptor = descriptor()?;
    let artifacts = Arc::new(Artifacts::new(descriptor_object.clone(), &descriptor));
    let publisher = Arc::new(Publisher::default());
    let tram_plan = tram(vec![binding()?])?;
    let executor = executor_with_policy(
        tram_plan,
        artifacts,
        Arc::new(Engine::default()),
        Arc::new(AuditRecorder {
            events: Default::default(),
            fail: true,
        }),
        AuditFailurePolicy::BestEffort,
    )?;
    let runner = SystemRunner::new(
        RunnerConfig::default(),
        Arc::new(NoWork),
        publisher.clone(),
        executor,
    )?;
    runner.process(&job(BINDING_ID, descriptor_object)?).await?;
    assert_eq!(publisher.0.lock().await.len(), 1);
    Ok(())
}

#[tokio::test]
async fn unknown_binding_id_is_rejected() -> anyhow::Result<()> {
    let descriptor_object = object("descriptors/csv-to-json-0.1.0.json", "application/json")?;
    let descriptor = descriptor()?;
    let artifacts = Arc::new(Artifacts::new(descriptor_object.clone(), &descriptor));
    let runner = system_runner(
        tram(vec![binding()?])?,
        artifacts,
        Arc::new(Engine::default()),
        Arc::new(Publisher::default()),
        Arc::new(AuditRecorder::default()),
    )?;
    let error = runner
        .process(&job("does-not-exist", descriptor_object)?)
        .await
        .expect_err("unknown binding id must be rejected");
    assert!(error.to_string().contains("unknown component binding id"));
    Ok(())
}

#[tokio::test]
async fn a_system_runner_accepts_multiple_non_service_bindings() -> anyhow::Result<()> {
    let descriptor_object = object("descriptors/csv-to-json-0.1.0.json", "application/json")?;
    let descriptor = descriptor()?;
    let artifacts = Arc::new(Artifacts::new(descriptor_object.clone(), &descriptor));

    let mut second = binding()?;
    second.id = "second-binding".into();
    second.component_id = ComponentId::declared("valle.other")?;
    second.version = Some(ComponentVersion::declared("0.1.0")?);

    let runner = system_runner(
        tram(vec![binding()?, second])?,
        artifacts,
        Arc::new(Engine::default()),
        Arc::new(Publisher::default()),
        Arc::new(AuditRecorder::default()),
    )?;

    runner.process(&job(BINDING_ID, descriptor_object)?).await?;
    Ok(())
}

#[tokio::test]
async fn descriptor_with_wrong_component_id_is_rejected() -> anyhow::Result<()> {
    let descriptor_object = object("descriptors/csv-to-json-0.1.0.json", "application/json")?;
    let mut descriptor = descriptor()?;
    descriptor.component_id = ComponentId::declared("valle.something-else")?;
    let artifacts = Arc::new(Artifacts::new(descriptor_object.clone(), &descriptor));
    let runner = system_runner(
        tram(vec![binding()?])?,
        artifacts,
        Arc::new(Engine::default()),
        Arc::new(Publisher::default()),
        Arc::new(AuditRecorder::default()),
    )?;
    let error = runner
        .process(&job(BINDING_ID, descriptor_object)?)
        .await
        .expect_err("mismatched component id must be rejected");
    assert!(error.to_string().contains("does not match tram binding"));
    Ok(())
}

#[tokio::test]
async fn descriptor_with_wrong_version_is_rejected() -> anyhow::Result<()> {
    let descriptor_object = object("descriptors/csv-to-json-0.1.0.json", "application/json")?;
    let mut descriptor = descriptor()?;
    descriptor.version = ComponentVersion::declared("9.9.9")?;
    let artifacts = Arc::new(Artifacts::new(descriptor_object.clone(), &descriptor));
    let runner = system_runner(
        tram(vec![binding()?])?,
        artifacts,
        Arc::new(Engine::default()),
        Arc::new(Publisher::default()),
        Arc::new(AuditRecorder::default()),
    )?;
    let error = runner
        .process(&job(BINDING_ID, descriptor_object)?)
        .await
        .expect_err("mismatched component version must be rejected");
    assert!(error.to_string().contains("does not match tram binding"));
    Ok(())
}

#[tokio::test]
async fn descriptor_capabilities_exceeding_the_binding_grant_are_rejected() -> anyhow::Result<()> {
    let descriptor_object = object("descriptors/csv-to-json-0.1.0.json", "application/json")?;
    let mut descriptor = descriptor()?;
    descriptor.required_capabilities = BTreeSet::from([capability_ungranted()]);
    let artifacts = Arc::new(Artifacts::new(descriptor_object.clone(), &descriptor));
    let engine = Arc::new(Engine::default());
    let runner = system_runner(
        tram(vec![binding()?])?,
        artifacts,
        Arc::clone(&engine),
        Arc::new(Publisher::default()),
        Arc::new(AuditRecorder::default()),
    )?;
    let error = runner
        .process(&job(BINDING_ID, descriptor_object)?)
        .await
        .expect_err("ungranted capability must be rejected");
    assert!(error.to_string().contains("capability"));
    use std::sync::atomic::Ordering;
    assert_eq!(
        engine.executed.load(Ordering::Relaxed),
        0,
        "a rejected descriptor must never reach the engine"
    );
    Ok(())
}

#[tokio::test]
async fn descriptor_contracts_exceeding_the_binding_contracts_are_rejected() -> anyhow::Result<()> {
    let descriptor_object = object("descriptors/csv-to-json-0.1.0.json", "application/json")?;
    let mut descriptor = descriptor()?;
    descriptor
        .emits
        .insert(ContractId::declared("records.csv.extra")?);
    let artifacts = Arc::new(Artifacts::new(descriptor_object.clone(), &descriptor));
    let runner = system_runner(
        tram(vec![binding()?])?,
        artifacts,
        Arc::new(Engine::default()),
        Arc::new(Publisher::default()),
        Arc::new(AuditRecorder::default()),
    )?;
    let error = runner
        .process(&job(BINDING_ID, descriptor_object)?)
        .await
        .expect_err("undeclared contract must be rejected");
    assert!(error.to_string().contains("contract"));
    Ok(())
}

#[tokio::test]
async fn input_contract_not_accepted_by_the_descriptor_is_rejected() -> anyhow::Result<()> {
    let descriptor_object = object("descriptors/csv-to-json-0.1.0.json", "application/json")?;
    let mut wide_binding = binding()?;
    // Widen the binding so only the descriptor is the limiting factor.
    wide_binding
        .accepts
        .insert(ContractId::declared("document.other")?);
    let descriptor = descriptor()?;
    let artifacts = Arc::new(Artifacts::new(descriptor_object.clone(), &descriptor));
    let runner = system_runner(
        tram(vec![wide_binding])?,
        artifacts,
        Arc::new(Engine::default()),
        Arc::new(Publisher::default()),
        Arc::new(AuditRecorder::default()),
    )?;
    let mut job = job(BINDING_ID, descriptor_object)?;
    job.inputs[0].contract = ContractId::declared("document.other")?;
    let error = runner
        .process(&job)
        .await
        .expect_err("input contract not accepted by descriptor must be rejected");
    assert!(error.to_string().contains("does not accept input contract"));
    Ok(())
}

#[tokio::test]
async fn denied_job_authorization_never_reaches_the_engine() -> anyhow::Result<()> {
    // A scope mismatch is rejected by `authorize_job`, the very first
    // security check `execute_job` performs — this proves nothing after it
    // (descriptor resolution, compilation, execution) ever runs.
    let descriptor_object = object("descriptors/csv-to-json-0.1.0.json", "application/json")?;
    let descriptor = descriptor()?;
    let artifacts = Arc::new(Artifacts::new(descriptor_object.clone(), &descriptor));
    let engine = Arc::new(Engine::default());
    let runner = system_runner(
        tram(vec![binding()?])?,
        artifacts,
        Arc::clone(&engine),
        Arc::new(Publisher::default()),
        Arc::new(AuditRecorder::default()),
    )?;

    let tenant = Arc::new(valle_core::context::TenantContext::authenticated(
        valle_core::context::TenantId::authenticated("tenant-a")?,
        "cell-1",
        1,
    )?);
    let mut tenant_scoped = job(BINDING_ID, descriptor_object)?;
    tenant_scoped.execution =
        valle_core::context::ExecutionContext::private("execution-1", "trace-1", tenant);

    let error = runner
        .process(&tenant_scoped)
        .await
        .expect_err("tenant-scoped job sent to a public-only tram must be denied");
    assert!(matches!(error, vworker::WorkerError::Unauthorized(_)));
    use std::sync::atomic::Ordering;
    assert_eq!(engine.compiled.load(Ordering::Relaxed), 0);
    assert_eq!(engine.executed.load(Ordering::Relaxed), 0);
    Ok(())
}
