//! Building the runtime a worker will be for the rest of its life.
//!
//! The lane is decided once, here, by the pinned plan — never by the running
//! process — and the two lanes share only what they genuinely both need:
//!
//! ```text
//! assemble_common_transport
//!   ├─ NATS work source
//!   ├─ NATS result publisher
//!   ├─ audit sink
//!   ├─ health
//!   ├─ runtime status
//!   └─ runner configuration
//!
//! assemble_system                     assemble_service
//!   ├─ common transport                 ├─ common transport
//!   ├─ artifact resolver                ├─ NativeServiceClient
//!   ├─ Wasmtime                         └─ NativeServiceExecutor
//!   └─ ComponentExecutor
//! ```
//!
//! The asymmetry is the point. A service worker constructs no Wasmtime engine,
//! no component cache, no WIT resolver, and no ClickHouse or PostgreSQL
//! client, because it will never use one: its job is to authorize work and
//! hand it to the service beside it. Building those anyway would mean a
//! service pod carried a WASM runtime's memory footprint and a database
//! client's credentials for no reason at all.

use std::{collections::BTreeSet, sync::Arc, time::Duration};

use valle_core::{
    audit::{AuditSink, AuditSinkPlan, WorkerIdentity},
    objects::ContentDigest,
    plans::{InputTransport, OutputTransport, RuntimeLane, SystemRunnerPlan},
    transport::{PublishedResultPublisher, ResultPublisher, WorkSource},
};

use crate::{
    HealthFile, NativeServiceExecutor, PinnedPlanAuthorizer, PlanSource, Runner, RunnerConfig,
    ServiceRunner, SystemRunner, WorkerBootstrap,
    adapters::{
        CachedArtifactResolver, DEFAULT_HANDSHAKE_BUDGET, DataClients, DescriptorKeyring,
        MinioArtifactStore, MinioConnection, MinioObjectStores, NativeServiceClient,
        NatsResultPublisher, NatsWorkSource, RuntimeStatusIdentity, RuntimeStatusPublisher,
        SnoopAuditAdapter, WasmtimeVactEngine,
        nats::cancellations::{JobCancellations, NatsJobCancellations},
    },
    executor::ComponentExecutor,
};

/// Everything both lanes need, built exactly once per process.
///
/// It stops at the boundary where the lanes diverge: there is no executor
/// here, because the two executors have nothing in common to build.
struct CommonTransport {
    plan: Arc<SystemRunnerPlan>,
    source: Arc<dyn WorkSource>,
    /// The concrete publisher, kept concrete so each lane can take whichever
    /// of its two traits it needs.
    publisher: Arc<NatsResultPublisher>,
    audit: Arc<dyn AuditSink>,
    health: Arc<HealthFile>,
    runtime_status: Arc<RuntimeStatusPublisher>,
    config: RunnerConfig,
    worker_identity: Arc<WorkerIdentity>,
    deployment_id: String,
    replica: u32,
    /// Retained so the system lane can build its object-store clients from the
    /// same connection the plan publisher uses.
    minio: MinioConnection,
    cancellations: Arc<dyn JobCancellations>,
}

/// Assembles pooled ECS system bindings after checking that the pinned plan
/// belongs to the system lane.
pub async fn assemble_system(
    bootstrap: &WorkerBootstrap,
    source: PlanSource,
) -> anyhow::Result<Runner> {
    let common = assemble_common_transport(bootstrap, source, RuntimeLane::System).await?;
    let plan = Arc::clone(&common.plan);

    // Only the system lane resolves artifacts, so only the system lane needs
    // a keyring, a cache root, or object-store read routes.
    let read_routes = read_routes(bootstrap)?;
    let mut object_stores = MinioObjectStores::default();
    for (store_id, bucket) in read_routes {
        object_stores.register(&store_id, &bucket, common.minio.bucket(&bucket)?)?;
    }
    let artifact_store = Arc::new(MinioArtifactStore::new(
        object_stores,
        plan.worker.artifact_cache_bytes,
    )?);
    let keyring = DescriptorKeyring::from_json(&required("VWORKER_DESCRIPTOR_KEYS_JSON")?)?;
    let artifacts = Arc::new(
        CachedArtifactResolver::new(
            artifact_store,
            &bootstrap.cache_root,
            plan.worker.artifact_cache_bytes,
            keyring,
        )
        .await?,
    );

    let data = Arc::new(DataClients::from_environment(&plan).await?);
    let engine = Arc::new(
        WasmtimeVactEngine::new()?
            .with_data_clients(data)
            .with_component_identity(&common.deployment_id, &plan.tram_id, common.replica),
    );

    let executor = Arc::new(ComponentExecutor::new(
        Arc::clone(&plan),
        artifacts,
        engine,
        Arc::new(PinnedPlanAuthorizer::new(&plan)),
        Arc::clone(&common.audit),
        plan.audit.failure_policy,
        Arc::clone(&common.worker_identity),
    )?);

    let publisher: Arc<dyn ResultPublisher> = Arc::clone(&common.publisher) as _;
    let runner = SystemRunner::new(common.config, common.source, publisher, executor)?
        .with_health(common.health)
        .with_runtime_status(common.runtime_status);
    Ok(Runner::System(Arc::new(runner)))
}

/// Assembles one resident service binding.
///
/// The native image was authorized against the binding and pinned by digest
/// when Valled rendered this pod, so there is no artifact to resolve and
/// nothing to compile. What this lane builds instead is the authenticated
/// loopback client that reaches the service in the container beside it.
pub async fn assemble_service(
    bootstrap: &WorkerBootstrap,
    source: PlanSource,
) -> anyhow::Result<Runner> {
    let common = assemble_common_transport(bootstrap, source, RuntimeLane::Service).await?;
    let plan = Arc::clone(&common.plan);

    let client = Arc::new(NativeServiceClient::from_environment(&common.deployment_id).await?);
    // Both containers in this pod started at the same moment, so the first
    // handshake usually races the service's listener. Waiting for it is the
    // difference between an ordinary cold start and a crash loop; a
    // *contradictory* identity still fails immediately, because no amount of
    // waiting turns the wrong service into the right one.
    if let Ok(service_id) = std::env::var("VWORKER_SERVICE_ID") {
        let budget = handshake_budget()?;
        client
            .await_identity(&service_id, budget)
            .await
            .map_err(|error| {
                anyhow::anyhow!("the pod-local native service is unusable: {error}")
            })?;
    }

    let executor = Arc::new(NativeServiceExecutor::new(
        Arc::clone(&plan),
        client,
        Arc::new(PinnedPlanAuthorizer::new(&plan)),
        Arc::clone(&common.audit),
        plan.audit.failure_policy,
        Arc::clone(&common.worker_identity),
    )?);

    let publisher: Arc<dyn PublishedResultPublisher> = Arc::clone(&common.publisher) as _;
    let runner = ServiceRunner::new(common.config, common.source, publisher, executor)?
        .with_health(common.health)
        .with_runtime_status(common.runtime_status)
        .with_cancellations(common.cancellations);
    Ok(Runner::Service(Arc::new(runner)))
}

/// Builds the NATS, audit, health, and status plumbing both lanes share.
async fn assemble_common_transport(
    bootstrap: &WorkerBootstrap,
    source: PlanSource,
    expected_lane: RuntimeLane,
) -> anyhow::Result<CommonTransport> {
    let actual_lane = source.plan.runtime_lane()?;
    anyhow::ensure!(
        actual_lane == expected_lane,
        "{} assembly received a {:?} runner plan",
        match expected_lane {
            RuntimeLane::System => "system",
            RuntimeLane::Service => "service",
        },
        actual_lane
    );
    let plan = Arc::new(source.plan);
    let nats = async_nats::connect(required("NATS_URL")?).await?;
    let jetstream = async_nats::jetstream::new(nats);

    let (input_subject, consumer_name) = match &plan.transport.input {
        InputTransport::Nats { subject, consumer } => (subject.clone(), consumer.clone()),
        InputTransport::Local => anyhow::bail!("the production worker requires NATS input"),
    };
    let stream_name = jetstream.stream_by_subject(&input_subject).await?;
    let stream = jetstream.get_stream(stream_name).await?;
    let consumer: async_nats::jetstream::consumer::PullConsumer = stream
        .get_consumer(&consumer_name)
        .await
        .map_err(|error| anyhow::anyhow!(error.to_string()))?;
    let dead_letter_subject = std::env::var("VWORKER_DEAD_LETTER_SUBJECT")
        .unwrap_or_else(|_| format!("{input_subject}.dead"));
    let work_source = Arc::new(NatsWorkSource::new(
        consumer,
        jetstream.clone(),
        &input_subject,
        &plan.system_id,
        &plan.tram_id,
        dead_letter_subject,
    )?);

    let minio = MinioConnection::from_environment()?;
    let output_subject = match &plan.transport.output {
        OutputTransport::Nats { subject } => subject.clone(),
        OutputTransport::Stdout => anyhow::bail!("the production worker requires NATS output"),
    };
    let output_store_id = optional("VWORKER_OUTPUT_STORE", "primary");
    let output_bucket = optional("VWORKER_OUTPUT_BUCKET", "valle-results");
    let output_prefix = optional(
        "VWORKER_OUTPUT_PREFIX",
        &format!("systems/{}/{}", plan.system_id, plan.tram_id),
    );
    let publisher = Arc::new(NatsResultPublisher::new(
        jetstream.clone(),
        output_subject,
        &plan.system_id,
        &plan.tram_id,
        output_store_id,
        &output_bucket,
        output_prefix,
        minio.bucket(&output_bucket)?,
    )?);

    let audit_subject = match &plan.audit.sink {
        AuditSinkPlan::Snoop { subject } => subject.clone(),
    };
    let audit = Arc::new(SnoopAuditAdapter::new(jetstream.clone(), audit_subject)?);

    let deployment_id = required("VWORKER_DEPLOYMENT_ID")?;
    let instance_id = std::env::var("VWORKER_INSTANCE_ID")
        .or_else(|_| std::env::var("HOSTNAME"))
        .map_err(|_| anyhow::anyhow!("VWORKER_INSTANCE_ID or HOSTNAME is required"))?;
    let replica = std::env::var("VWORKER_REPLICA")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(0);

    let plan_digest = ContentDigest::blake3(source.digest)?;
    let worker_identity = Arc::new(WorkerIdentity {
        system_id: plan.system_id.clone(),
        deployment_id: deployment_id.clone(),
        instance_id: instance_id.clone(),
        plan_digest: plan_digest.clone(),
    });

    let config = RunnerConfig {
        dead_letter_after_attempt: optional("VWORKER_DEAD_LETTER_AFTER", "3").parse()?,
        heartbeat_interval: Duration::from_secs(
            optional("VWORKER_HEARTBEAT_SECONDS", "30").parse()?,
        ),
        maximum_concurrency: plan.worker.maximum_concurrency as usize,
    };
    let health = Arc::new(HealthFile::new(&bootstrap.health_file));

    // Runtime status cannot be inferred from a container/pod name: identity
    // comes from `plan.tram_id` (the runner id) and from information the
    // runtime injects explicitly.
    let runtime_status = Arc::new(RuntimeStatusPublisher::new(
        jetstream.clone(),
        RuntimeStatusIdentity {
            deployment_id: deployment_id.clone(),
            world_id: plan.system_id.clone(),
            runner_id: plan.tram_id.clone(),
            plan_digest,
            runtime_kind: optional("VWORKER_RUNTIME_KIND", "unknown"),
            instance: valle_core::runtime_status::RuntimeInstanceIdentity {
                instance_id: instance_id.clone(),
                instance_name: std::env::var("VWORKER_INSTANCE_NAME").unwrap_or(instance_id),
                replica: Some(replica),
            },
        },
    ));

    let cancellations: Arc<dyn JobCancellations> =
        Arc::new(NatsJobCancellations::new(jetstream.clone()));

    Ok(CommonTransport {
        cancellations,
        plan,
        source: work_source,
        publisher,
        audit,
        health,
        runtime_status,
        config,
        worker_identity,
        deployment_id,
        replica,
        minio,
    })
}

/// How long the service lane waits for its native service to come up.
///
/// Valled renders a 60-second startup probe, and the default budget sits
/// inside it so a worker reports a useful reason before Kubernetes restarts
/// the container for taking too long to start. Raising this past the probe's
/// window only swaps one failure for another.
fn handshake_budget() -> anyhow::Result<Duration> {
    let Ok(configured) = std::env::var("VWORKER_NATIVE_SERVICE_STARTUP_TIMEOUT_SECONDS") else {
        return Ok(DEFAULT_HANDSHAKE_BUDGET);
    };
    let seconds: u64 = configured.parse().map_err(|error| {
        anyhow::anyhow!("VWORKER_NATIVE_SERVICE_STARTUP_TIMEOUT_SECONDS is invalid: {error}")
    })?;
    anyhow::ensure!(
        (1..=600).contains(&seconds),
        "VWORKER_NATIVE_SERVICE_STARTUP_TIMEOUT_SECONDS must be between 1 and 600"
    );
    Ok(Duration::from_secs(seconds))
}

fn read_routes(bootstrap: &WorkerBootstrap) -> anyhow::Result<BTreeSet<(String, String)>> {
    let configured = std::env::var("VWORKER_MINIO_READ_ROUTES")
        .unwrap_or_else(|_| format!("{}:{}", bootstrap.plan_store, bootstrap.plan_bucket));
    let mut routes = BTreeSet::new();
    for route in configured.split(',') {
        let (store, bucket) = route
            .trim()
            .split_once(':')
            .ok_or_else(|| anyhow::anyhow!("MinIO read route must be `store:bucket`"))?;
        anyhow::ensure!(
            !store.is_empty() && !bucket.is_empty(),
            "empty MinIO read route"
        );
        routes.insert((store.to_owned(), bucket.to_owned()));
    }
    anyhow::ensure!(!routes.is_empty(), "worker has no MinIO read routes");
    Ok(routes)
}

fn required(name: &str) -> anyhow::Result<String> {
    let value = std::env::var(name).map_err(|_| anyhow::anyhow!("{name} is required"))?;
    anyhow::ensure!(!value.trim().is_empty(), "{name} cannot be empty");
    Ok(value)
}

fn optional(name: &str, default: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| default.to_owned())
}
