//! The service lane end to end, against a mock loopback HTTP service.
//!
//! What these tests are really pinning down is that the service lane is a
//! *different path with the same authority*: no Wasmtime, no artifact
//! resolution, no compilation — and yet the binding is still the only thing
//! that decides what may run and what may come back.

mod support;

use std::{sync::Arc, time::Duration};

use support::{
    AuditRecorder, DelayedNativeService, FailingPublisher, MOCK_AUTH_TOKEN, MockBehavior,
    MockNativeService, NoWork, QueuedWork, ReferencePublisher, SERVICE_BINDING_ID, binding,
    native_executor, object, service_binding, service_job, tram, tram_with_scope,
};
use valle_core::{
    audit::AuditEventKind,
    context::{ExecutionContext, TenantContext, TenantId},
    plans::ScopePolicy,
    transport::{Delivery, FailureDisposition, WorkSource},
};
use vworker::{IdentityError, NativeServiceClient, RunnerConfig, ServiceRunner, WorkerError};

/// The one result shape a native service returns: references, never bodies.
fn result_body() -> String {
    r#"{
      "schema_version": 1,
      "outputs": [{
        "contract": "records.csv.json",
        "object": {
          "store_id": "primary",
          "bucket": "valle-results",
          "object_key": "services/csv/page-1.json",
          "digest": {"algorithm": "blake3", "hex": "cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc"},
          "size_bytes": 4096,
          "media_type": "application/json"
        },
        "emitted_records": 7
      }]
    }"#
    .to_owned()
}

async fn runner(
    behavior: MockBehavior,
) -> anyhow::Result<(
    MockNativeService,
    Arc<ServiceRunner>,
    Arc<ReferencePublisher>,
)> {
    let service = MockNativeService::start(behavior).await?;
    let executor = native_executor(
        tram(vec![service_binding()?])?,
        service.base_url(),
        service.token_file(),
        Arc::new(AuditRecorder::default()),
    )
    .await?;
    let publisher = Arc::new(ReferencePublisher::default());
    let runner = Arc::new(ServiceRunner::new(
        RunnerConfig::default(),
        Arc::new(NoWork),
        publisher.clone(),
        executor,
    )?);
    Ok((service, runner, publisher))
}

#[tokio::test]
async fn a_service_job_reaches_the_localhost_service_and_never_wasmtime() -> anyhow::Result<()> {
    // There is no `Engine` double anywhere in this test, and no `Artifacts`
    // double either. The service lane cannot reach Wasmtime because it is
    // never handed one — that is the structural claim, and it is enforced by
    // `ServiceRunner::new` taking a `NativeServiceExecutor`.
    let (service, runner, publisher) = runner(MockBehavior::ok(result_body())).await?;

    runner.process(&service_job(SERVICE_BINDING_ID)?).await?;

    let recorded = service.recorded().await;
    let invocation = recorded
        .iter()
        .find(|request| request.path == "/v1/invoke")
        .expect("the worker called the fixed invocation path");
    assert_eq!(invocation.method, "POST");

    // The published output is the reference the service returned, not a
    // second object the worker made from its bytes.
    let published = publisher.0.lock().await;
    assert_eq!(published.len(), 1);
    assert_eq!(published[0].object.object_key(), "services/csv/page-1.json");
    assert_eq!(published[0].object.size_bytes(), 4096);
    assert_eq!(published[0].emitted_records, 7);
    Ok(())
}

#[tokio::test]
async fn the_bearer_token_and_identity_headers_are_sent_on_every_call() -> anyhow::Result<()> {
    let service = MockNativeService::start(MockBehavior::ok(result_body())).await?;
    let executor = native_executor(
        tram_with_scope(vec![service_binding()?], ScopePolicy::PublicOrTenant)?,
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
    )?;

    // A private job acts as its tenant; the worker never invents one and
    // never lets the job body choose one.
    let tenant = Arc::new(TenantContext::authenticated(
        TenantId::authenticated("tenant-a")?,
        "cell-1",
        1,
    )?);
    let mut private = service_job(SERVICE_BINDING_ID)?;
    private.execution = ExecutionContext::private("execution-1", "trace-1", tenant);
    runner.process(&private).await?;

    let recorded = service.recorded().await;
    let invocation = recorded
        .iter()
        .find(|request| request.path == "/v1/invoke")
        .expect("the worker called the service");

    assert_eq!(
        invocation.header("authorization"),
        Some(format!("Bearer {MOCK_AUTH_TOKEN}").as_str())
    );
    assert_eq!(invocation.header("x-valle-principal-id"), Some("tenant-a"));
    assert_eq!(invocation.header("x-valle-space-id"), Some("cell-1"));
    assert_eq!(
        invocation.header("x-valle-deployment-id"),
        Some("development")
    );

    // Identity is in headers, not in the body: a document a service
    // deserializes must never be able to name its own principal.
    assert!(!invocation.body.contains("x-valle"), "{}", invocation.body);
    assert!(
        !invocation.body.contains(MOCK_AUTH_TOKEN),
        "the token must not travel in the body"
    );
    // Nor is there any orchestration in it.
    for forbidden in ["nats", "subject", "plan_key", "descriptor"] {
        assert!(
            !invocation.body.to_ascii_lowercase().contains(forbidden),
            "{forbidden} leaked into the invocation: {}",
            invocation.body
        );
    }
    Ok(())
}

#[tokio::test]
async fn a_public_job_acts_as_the_fixed_internal_identity() -> anyhow::Result<()> {
    let (service, runner, _) = runner(MockBehavior::ok(result_body())).await?;

    runner.process(&service_job(SERVICE_BINDING_ID)?).await?;

    let recorded = service.recorded().await;
    let invocation = recorded
        .iter()
        .find(|request| request.path == "/v1/invoke")
        .unwrap();
    assert_eq!(
        invocation.header("x-valle-principal-id"),
        Some(vworker::INTERNAL_PRINCIPAL_ID)
    );
    assert_eq!(
        invocation.header("x-valle-space-id"),
        Some(vworker::INTERNAL_SPACE_ID)
    );
    Ok(())
}

#[tokio::test]
async fn a_job_targeting_another_binding_is_rejected_before_any_http_call() -> anyhow::Result<()> {
    let (service, runner, _) = runner(MockBehavior::ok(result_body())).await?;

    let error = runner
        .process(&service_job("some-other-binding")?)
        .await
        .expect_err("a job targeting a different binding must be rejected");

    assert!(
        matches!(error, WorkerError::Invalid(ref message) if message.contains("different binding"))
    );
    assert!(
        service
            .recorded()
            .await
            .iter()
            .all(|request| request.path != "/v1/invoke"),
        "an unauthorized job must not reach the service at all"
    );
    Ok(())
}

#[tokio::test]
async fn a_non_service_binding_cannot_be_driven_through_the_service_lane() -> anyhow::Result<()> {
    let service = MockNativeService::start(MockBehavior::ok(result_body())).await?;
    let executor = native_executor(
        tram(vec![binding()?])?,
        service.base_url(),
        service.token_file(),
        Arc::new(AuditRecorder::default()),
    )
    .await?;

    // `ServiceRunner::new` refuses the plan outright, and the executor
    // refuses the job even if one were constructed another way. Both checks
    // exist because they fail at different times: one at assembly, one per
    // job.
    assert!(
        ServiceRunner::new(
            RunnerConfig::default(),
            Arc::new(NoWork),
            Arc::new(ReferencePublisher::default()),
            Arc::clone(&executor),
        )
        .is_err()
    );

    let error = executor
        .execute_job(&service_job(support::BINDING_ID)?)
        .await
        .expect_err("a worker binding is not reachable through the service lane");
    assert!(
        error.to_string().contains("not a service binding"),
        "{error}"
    );
    Ok(())
}

#[tokio::test]
async fn a_refused_connection_is_retryable() -> anyhow::Result<()> {
    let (base_url, token_file, _directory) = MockNativeService::unreachable().await?;
    let executor = native_executor(
        tram(vec![service_binding()?])?,
        &base_url,
        &token_file,
        Arc::new(AuditRecorder::default()),
    )
    .await?;

    let error = executor
        .execute_job(&service_job(SERVICE_BINDING_ID)?)
        .await
        .expect_err("a service that is not listening must fail the job");

    // Retryable: the pod's readiness gate keeps a worker out of rotation
    // while its service starts, so this is transient by construction.
    assert!(error.retryable(), "{error}");
    Ok(())
}

#[tokio::test]
async fn a_connection_closed_without_an_answer_is_retryable() -> anyhow::Result<()> {
    let (_service, runner, _) = runner(MockBehavior::Close).await?;

    let error = runner
        .process(&service_job(SERVICE_BINDING_ID)?)
        .await
        .expect_err("a reset connection must fail the job");

    assert!(error.retryable(), "{error}");
    Ok(())
}

#[tokio::test]
async fn a_timeout_is_retryable_and_bounded_by_the_bindings_deadline() -> anyhow::Result<()> {
    // `service_binding` sets `timeout_ms: 5_000`; the mock hangs for a
    // minute, so the binding's deadline is what ends this.
    let (_service, runner, _) = runner(MockBehavior::Hang).await?;

    let started = std::time::Instant::now();
    let error = runner
        .process(&service_job(SERVICE_BINDING_ID)?)
        .await
        .expect_err("a hung service must not hold a worker slot forever");

    assert!(error.retryable(), "{error}");
    assert!(
        started.elapsed() < Duration::from_secs(30),
        "the binding's deadline did not apply"
    );
    Ok(())
}

#[tokio::test]
async fn the_status_table_decides_retry_not_the_service() -> anyhow::Result<()> {
    for (status, code, retryable) in [
        (503, "service_unavailable", true),
        (504, "operation_timeout", true),
        (429, "too_many_requests", true),
        (502, "bad_gateway", true),
        // Terminal even though the mock's body claims `retryable: true`: a
        // service may decline a retry, but it cannot demand one.
        (401, "unauthenticated", false),
        (403, "forbidden", false),
        (400, "invalid_request", false),
        (404, "not_found", false),
        (409, "idempotency_conflict", false),
        (501, "not_implemented", false),
    ] {
        let (_service, runner, _) = runner(MockBehavior::failure(status, code)).await?;
        let error = runner
            .process(&service_job(SERVICE_BINDING_ID)?)
            .await
            .expect_err("a service failure must fail the job");
        assert_eq!(error.retryable(), retryable, "HTTP {status}: {error}");
        // The operator gets the service's own code and request id.
        assert!(error.to_string().contains(code), "{error}");
    }
    Ok(())
}

#[tokio::test]
async fn a_malformed_successful_response_is_a_terminal_contract_failure() -> anyhow::Result<()> {
    for body in [
        "not json at all",
        // A success status with a body the contract does not describe.
        r#"{"schema_version":1}"#,
        // A schema version this build does not speak.
        r#"{"schema_version":99,"outputs":[]}"#,
    ] {
        let (_service, runner, _) = runner(MockBehavior::ok(body)).await?;
        let error = runner
            .process(&service_job(SERVICE_BINDING_ID)?)
            .await
            .expect_err("a malformed result must fail the job");
        // Terminal: retrying cannot make a service honor its own contract.
        assert!(!error.retryable(), "{body}: {error}");
    }
    Ok(())
}

#[tokio::test]
async fn a_service_cannot_emit_a_contract_its_binding_does_not_grant() -> anyhow::Result<()> {
    let body = result_body().replace("records.csv.json", "fact-candidate");
    let (_service, runner, publisher) = runner(MockBehavior::ok(body)).await?;

    let error = runner
        .process(&service_job(SERVICE_BINDING_ID)?)
        .await
        .expect_err("an ungranted output contract must be rejected");

    assert!(error.to_string().contains("undeclared contract"), "{error}");
    assert!(
        publisher.0.lock().await.is_empty(),
        "nothing may be published from a rejected result"
    );
    Ok(())
}

#[tokio::test]
async fn a_malformed_object_reference_is_rejected() -> anyhow::Result<()> {
    let cases = [
        // A key that escapes its prefix.
        ("services/csv/page-1.json", "../../etc/passwd"),
        // An absolute key.
        ("services/csv/page-1.json", "/etc/passwd"),
    ];
    for (from, to) in cases {
        let (_service, runner, publisher) =
            runner(MockBehavior::ok(result_body().replace(from, to))).await?;
        let error = runner
            .process(&service_job(SERVICE_BINDING_ID)?)
            .await
            .expect_err("an unsafe object reference must be rejected");
        assert!(!error.retryable(), "{to}: {error}");
        assert!(publisher.0.lock().await.is_empty());
    }

    // An empty object is not a result: a service that produced nothing should
    // return no output rather than a reference to zero bytes.
    let (_service, runner, _) = runner(MockBehavior::ok(
        result_body().replace("\"size_bytes\": 4096", "\"size_bytes\": 0"),
    ))
    .await?;
    assert!(
        runner
            .process(&service_job(SERVICE_BINDING_ID)?)
            .await
            .is_err()
    );
    Ok(())
}

#[tokio::test]
async fn a_result_beyond_the_binding_ceiling_is_rejected() -> anyhow::Result<()> {
    // `service_binding` caps output at 1 MiB.
    let body = result_body().replace("\"size_bytes\": 4096", "\"size_bytes\": 4194304");
    let (_service, runner, publisher) = runner(MockBehavior::ok(body)).await?;

    let error = runner
        .process(&service_job(SERVICE_BINDING_ID)?)
        .await
        .expect_err("a result beyond the binding ceiling must be rejected");

    assert!(error.to_string().contains("exceeding"), "{error}");
    assert!(publisher.0.lock().await.is_empty());
    Ok(())
}

#[tokio::test]
async fn the_service_lane_keeps_the_delivery_loops_retry_behavior() -> anyhow::Result<()> {
    let service = MockNativeService::start(MockBehavior::ok(result_body())).await?;
    let executor = native_executor(
        tram(vec![service_binding()?])?,
        service.base_url(),
        service.token_file(),
        Arc::new(AuditRecorder::default()),
    )
    .await?;

    let mut failing = service_job(SERVICE_BINDING_ID)?;
    failing.attempt = 0;
    let work = Arc::new(QueuedWork::new(vec![Delivery {
        token: "delivery-1".into(),
        job: failing,
    }]));
    let runner = Arc::new(ServiceRunner::new(
        RunnerConfig {
            dead_letter_after_attempt: 3,
            ..RunnerConfig::default()
        },
        Arc::clone(&work) as Arc<dyn WorkSource>,
        // The service succeeds; publication is what fails, and publication
        // failure is retryable in both lanes.
        Arc::new(FailingPublisher),
        executor,
    )?);

    runner.run().await?;

    let failed = work.failed.lock().await;
    assert_eq!(failed.len(), 1);
    assert_eq!(failed[0].1, FailureDisposition::Retry);
    assert!(work.acknowledged.lock().await.is_empty());
    Ok(())
}

#[tokio::test]
async fn the_service_lane_audits_the_same_job_lifecycle_the_component_lane_does()
-> anyhow::Result<()> {
    let service = MockNativeService::start(MockBehavior::ok(result_body())).await?;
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

    runner.process(&service_job(SERVICE_BINDING_ID)?).await?;

    for expected in [
        "JobReceived",
        "AuthorizationGranted",
        "ComponentStarted",
        "ComponentCompleted",
        "ResultPublished",
    ] {
        assert!(
            audit
                .any(|kind| format!("{kind:?}").starts_with(expected))
                .await,
            "the service lane did not audit {expected}"
        );
    }
    // No artifact was read, because none was resolved.
    assert!(
        !audit
            .any(|kind| matches!(kind, AuditEventKind::ObjectAccessed { .. }))
            .await,
        "the service lane must not resolve artifacts"
    );
    // And the audited size is the referenced size, not a buffered one.
    assert!(
        audit
            .any(|kind| match kind {
                AuditEventKind::ComponentCompleted { outputs, .. } =>
                    outputs.iter().any(|output| output.size_bytes == 4096),
                _ => false,
            })
            .await
    );
    Ok(())
}

#[tokio::test]
async fn the_client_refuses_an_endpoint_that_is_not_pod_local() -> anyhow::Result<()> {
    let service = MockNativeService::start(MockBehavior::ok(result_body())).await?;
    let token = service.token_file().to_str().unwrap();

    for hostile in [
        "http://vreader.valle.svc.cluster.local:8080",
        "https://127.0.0.1:8080",
        "http://user:secret@127.0.0.1:8080",
    ] {
        assert!(
            NativeServiceClient::connect(hostile, token, "development")
                .await
                .is_err(),
            "accepted {hostile}"
        );
    }
    Ok(())
}

#[tokio::test]
async fn the_handshake_waits_out_a_service_that_has_not_bound_its_port_yet() -> anyhow::Result<()> {
    // The real cold start: both containers begin at once, and the worker
    // reaches the port before the Sact process is listening on it. A single
    // attempt here would exit the worker and hand Kubernetes a crash loop.
    let service = DelayedNativeService::start(Duration::from_millis(400)).await?;
    let client = NativeServiceClient::connect(
        service.base_url(),
        service.token_file().to_str().unwrap(),
        "development",
    )
    .await?;

    client
        .await_identity("csv-service", Duration::from_secs(10))
        .await?;
    Ok(())
}

#[tokio::test]
async fn a_service_that_never_appears_gives_up_with_a_reason() -> anyhow::Result<()> {
    let (base_url, token_file, _directory) = MockNativeService::unreachable().await?;
    let client =
        NativeServiceClient::connect(&base_url, token_file.to_str().unwrap(), "development")
            .await?;

    let started = std::time::Instant::now();
    let error = client
        .await_identity("csv-service", Duration::from_millis(600))
        .await
        .expect_err("a service that never starts must fail the worker");

    assert!(matches!(error, IdentityError::Unavailable(_)), "{error}");
    assert!(error.to_string().contains("gave up after"), "{error}");
    // The budget is respected, so the surrounding startup probe stays the
    // outer bound rather than being overshot.
    assert!(started.elapsed() < Duration::from_secs(5));
    Ok(())
}

#[tokio::test]
async fn a_still_starting_service_is_waited_on_but_a_wrong_one_is_not() -> anyhow::Result<()> {
    // 503 is "not yet": the worker keeps waiting until its budget runs out.
    let starting = MockNativeService::start(MockBehavior::identity_status(503)).await?;
    let client = NativeServiceClient::connect(
        starting.base_url(),
        starting.token_file().to_str().unwrap(),
        "development",
    )
    .await?;
    let error = client
        .await_identity("csv-service", Duration::from_millis(400))
        .await
        .expect_err("a service stuck in startup must eventually fail the worker");
    assert!(matches!(error, IdentityError::Unavailable(_)), "{error}");
    assert!(
        starting.recorded().await.len() > 1,
        "a transient failure must be retried"
    );

    // A contradictory identity is not "not yet" — it is a mis-rendered pod,
    // and waiting cannot turn the wrong service into the right one.
    for (behavior, description) in [
        (
            MockBehavior::identity("some-other-service", "development"),
            "another service",
        ),
        (
            MockBehavior::identity("csv-service", "another-deployment"),
            "another deployment",
        ),
        // A 401 means the token is wrong, not that the service is starting.
        (MockBehavior::identity_status(401), "a refused credential"),
        (
            MockBehavior::Identity {
                status: 200,
                body: "not json".into(),
            },
            "a bad description",
        ),
    ] {
        let wrong = MockNativeService::start(behavior).await?;
        let client = NativeServiceClient::connect(
            wrong.base_url(),
            wrong.token_file().to_str().unwrap(),
            "development",
        )
        .await?;

        let started = std::time::Instant::now();
        let error = client
            .await_identity("csv-service", Duration::from_secs(30))
            .await
            .expect_err("a contradictory identity must fail the worker");

        assert!(
            matches!(error, IdentityError::Mismatched(_)),
            "{description}: {error}"
        );
        // Immediately, not after the budget.
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "{description} was retried"
        );
        assert_eq!(
            wrong.recorded().await.len(),
            1,
            "{description} must not be retried"
        );
    }
    Ok(())
}

#[tokio::test]
async fn an_unbounded_response_is_refused_without_being_buffered_first() -> anyhow::Result<()> {
    // Chunked, so there is no `Content-Length` to reject on: the limit has to
    // hold while the body is being read, or a service could stream the worker
    // out of memory while the check waited for the stream to end.
    let service = MockNativeService::start(MockBehavior::Flood).await?;
    let executor = native_executor(
        tram(vec![service_binding()?])?,
        service.base_url(),
        service.token_file(),
        Arc::new(AuditRecorder::default()),
    )
    .await?;

    let error = executor
        .execute_job(&service_job(SERVICE_BINDING_ID)?)
        .await
        .expect_err("an unbounded response must be refused");

    assert!(error.to_string().contains("size limit"), "{error}");
    assert!(!error.retryable(), "{error}");
    Ok(())
}

#[tokio::test]
async fn the_pinned_transform_is_forwarded_exactly_and_nothing_else_is() -> anyhow::Result<()> {
    let (service, runner, _) = runner(MockBehavior::ok(result_body())).await?;
    let transform = valle_core::services::TransformRef {
        id: "example-table".into(),
        revision: 3,
        digest: valle_core::objects::ContentDigest::blake3("d".repeat(64))?,
    };
    let mut job = service_job(SERVICE_BINDING_ID)?;
    job.native_service.as_mut().unwrap().transform = Some(transform.clone());
    runner.process(&job).await?;

    let recorded = service.recorded().await;
    let invocation = recorded
        .iter()
        .find(|request| request.path == "/v1/invoke")
        .expect("the worker called the service");
    let body: valle_core::services::NativeServiceInvocation =
        serde_json::from_str(&invocation.body)?;
    assert_eq!(body.transform, Some(transform));
    // The image and service identity are for the worker to check; the service
    // receives the binding, inputs, and pinned transform — no SQL, no target.
    let raw: serde_json::Value = serde_json::from_str(&invocation.body)?;
    assert!(raw.get("native_service").is_none());
    assert!(raw.get("sql").is_none());
    Ok(())
}

#[tokio::test]
async fn a_job_for_another_native_service_never_reaches_this_one() -> anyhow::Result<()> {
    let (service, runner, _) = runner(MockBehavior::ok(result_body())).await?;

    let mut foreign = service_job(SERVICE_BINDING_ID)?;
    foreign.native_service.as_mut().unwrap().service_id =
        valle_core::components::ComponentId::declared("valle:vtransform")?;
    let error = runner.process(&foreign).await.expect_err("foreign service");
    assert!(matches!(error, WorkerError::Unauthorized(_)), "{error}");

    let mut other_version = service_job(SERVICE_BINDING_ID)?;
    other_version.native_service.as_mut().unwrap().version =
        valle_core::components::ComponentVersion::declared("9.9.9")?;
    let error = runner
        .process(&other_version)
        .await
        .expect_err("unpinned version");
    assert!(matches!(error, WorkerError::Unauthorized(_)), "{error}");

    assert!(
        service
            .recorded()
            .await
            .iter()
            .all(|request| request.path != "/v1/invoke")
    );
    Ok(())
}

#[tokio::test]
async fn a_component_job_cannot_be_driven_through_the_service_lane() -> anyhow::Result<()> {
    let (service, runner, _) = runner(MockBehavior::ok(result_body())).await?;
    let component = support::job(
        SERVICE_BINDING_ID,
        object("descriptors/csv-to-json-0.1.0.json", "application/json")?,
    )?;
    let error = runner
        .process(&component)
        .await
        .expect_err("a component job has no native-service target");
    assert!(matches!(error, WorkerError::Invalid(_)), "{error}");
    assert!(
        service
            .recorded()
            .await
            .iter()
            .all(|request| request.path != "/v1/invoke")
    );
    Ok(())
}
