use std::{collections::BTreeSet, sync::Arc, time::Duration};

use valle_core::{
    audit::AuditSinkPlan,
    objects::ContentDigest,
    plans::{InputTransport, OutputTransport, RuntimeLane, SystemRunnerPlan},
    transport::{ResultPublisher, WorkSource},
};

use crate::{
    HealthFile, PinnedPlanAuthorizer, PlanSource, Runner, RunnerConfig, ServiceRunner,
    SystemRunner, WorkerBootstrap,
    adapters::{
        CachedArtifactResolver, DataClients, DescriptorKeyring, MinioArtifactStore,
        MinioConnection, MinioObjectStores, NatsResultPublisher, NatsWorkSource,
        RuntimeStatusIdentity, RuntimeStatusPublisher, SnoopAuditAdapter, WasmtimeVactEngine,
    },
    executor::ComponentExecutor,
};

/// Infrastructure shared by both runtime lanes, built exactly once per
/// process by `assemble_common`. Each lane's public entry point turns this
/// into its own `Runner` variant.
struct RuntimeAssembly {
    plan: Arc<SystemRunnerPlan>,
    source: Arc<dyn WorkSource>,
    publisher: Arc<dyn ResultPublisher>,
    executor: Arc<ComponentExecutor>,
    health: Arc<HealthFile>,
    runtime_status: Arc<RuntimeStatusPublisher>,
    config: RunnerConfig,
}

/// Assembles pooled ECS system bindings after checking that the pinned plan
/// belongs to the system lane.
pub async fn assemble_system(
    bootstrap: &WorkerBootstrap,
    source: PlanSource,
) -> anyhow::Result<Runner> {
    let assembly = assemble_common(bootstrap, source, RuntimeLane::System).await?;
    let runner = SystemRunner::new(
        assembly.config,
        assembly.source,
        assembly.publisher,
        assembly.executor,
    )?
    .with_health(assembly.health)
    .with_runtime_status(assembly.runtime_status);
    Ok(Runner::System(Arc::new(runner)))
}

/// Assembles one resident service binding. Services use the same signed,
/// content-addressed WASM bytes and the same NATS/MinIO/audit boundaries as
/// systems; the distinct lane controls their deployment lifecycle.
pub async fn assemble_service(
    bootstrap: &WorkerBootstrap,
    source: PlanSource,
) -> anyhow::Result<Runner> {
    let assembly = assemble_common(bootstrap, source, RuntimeLane::Service).await?;
    let runner = ServiceRunner::new(
        assembly.config,
        assembly.source,
        assembly.publisher,
        assembly.executor,
    )?
    .with_health(assembly.health)
    .with_runtime_status(assembly.runtime_status);
    Ok(Runner::Service(Arc::new(runner)))
}

/// Builds the infrastructure shared by both runtime lanes. Every client is
/// constructed once here and then owned by the `ComponentExecutor` (or the
/// resulting runner) for the process lifetime.
async fn assemble_common(
    bootstrap: &WorkerBootstrap,
    source: PlanSource,
    expected_lane: RuntimeLane,
) -> anyhow::Result<RuntimeAssembly> {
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
    let read_routes = read_routes(bootstrap)?;
    let mut object_stores = MinioObjectStores::default();
    for (store_id, bucket) in read_routes {
        object_stores.register(&store_id, &bucket, minio.bucket(&bucket)?)?;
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
    let data = Arc::new(DataClients::from_environment(&plan).await?);
    let engine = Arc::new(
        WasmtimeVactEngine::new()?
            .with_data_clients(data)
            .with_component_identity(&deployment_id, &plan.tram_id, replica),
    );

    let plan_digest = ContentDigest::blake3(source.digest)?;
    let worker_identity = Arc::new(valle_core::audit::WorkerIdentity {
        system_id: plan.system_id.clone(),
        deployment_id: deployment_id.clone(),
        instance_id: instance_id.clone(),
        plan_digest: plan_digest.clone(),
    });
    let authorizer = Arc::new(PinnedPlanAuthorizer::new(&plan));

    let executor = Arc::new(ComponentExecutor::new(
        Arc::clone(&plan),
        artifacts,
        engine,
        authorizer,
        audit,
        plan.audit.failure_policy,
        worker_identity,
    )?);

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
            deployment_id,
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

    Ok(RuntimeAssembly {
        plan,
        source: work_source,
        publisher,
        executor,
        health,
        runtime_status,
        config,
    })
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
