use std::{collections::BTreeSet, sync::Arc, time::Duration};

use virgil_core::{
    audit::{AuditSinkPlan, WorkerIdentity},
    objects::ContentDigest,
    plans::{InputTransport, OutputTransport},
};

use crate::{
    HealthFile, PinnedPlanAuthorizer, PlanSource, Worker, WorkerBootstrap, WorkerConfig,
    adapters::{
        CachedArtifactResolver, DataClients, DescriptorKeyring, MinioArtifactStore,
        MinioConnection, MinioObjectStores, NatsResultPublisher, NatsWorkSource, SnoopAuditAdapter,
        VactAbi, WasmtimeVactEngine,
    },
};

/// Builds the one concrete production runtime. Every client is constructed
/// once here and then owned by `Worker` (or its engine) for the process life.
pub async fn assemble_worker(
    bootstrap: &WorkerBootstrap,
    source: PlanSource,
) -> anyhow::Result<Arc<Worker>> {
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
        &plan.subsystem_id,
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
    let output_bucket = optional("VWORKER_OUTPUT_BUCKET", "virgil-results");
    let output_prefix = optional(
        "VWORKER_OUTPUT_PREFIX",
        &format!("systems/{}/{}", plan.subsystem_id, plan.tram_id),
    );
    let publisher = Arc::new(NatsResultPublisher::new(
        jetstream.clone(),
        output_subject,
        &plan.subsystem_id,
        &plan.tram_id,
        output_store_id,
        &output_bucket,
        output_prefix,
        minio.bucket(&output_bucket)?,
    )?);

    let audit_subject = match &plan.audit.sink {
        AuditSinkPlan::Snoop { subject } => subject.clone(),
    };
    let audit = Arc::new(SnoopAuditAdapter::new(jetstream, audit_subject)?);

    let data = Arc::new(DataClients::from_environment(&plan).await?);
    let abi = match optional("VWORKER_VACT_ABI", "component_v1").as_str() {
        "component_v1" => VactAbi::ComponentV1,
        "demo_v0_1" => VactAbi::DemoV0_1,
        value => anyhow::bail!("unsupported VWORKER_VACT_ABI `{value}`"),
    };
    let engine = Arc::new(WasmtimeVactEngine::new(abi)?.with_data_clients(data));

    let worker_identity = Arc::new(WorkerIdentity {
        subsystem_id: plan.subsystem_id.clone(),
        deployment_id: required("VWORKER_DEPLOYMENT_ID")?,
        instance_id: std::env::var("VWORKER_INSTANCE_ID")
            .or_else(|_| std::env::var("HOSTNAME"))
            .map_err(|_| anyhow::anyhow!("VWORKER_INSTANCE_ID or HOSTNAME is required"))?,
        plan_digest: ContentDigest::blake3(source.digest)?,
    });
    let config = WorkerConfig {
        dead_letter_after_attempt: optional("VWORKER_DEAD_LETTER_AFTER", "3").parse()?,
        audit_failure_policy: plan.audit.failure_policy,
        heartbeat_interval: Duration::from_secs(
            optional("VWORKER_HEARTBEAT_SECONDS", "30").parse()?,
        ),
    };
    let authorizer = Arc::new(PinnedPlanAuthorizer::new(&plan));
    let health = Arc::new(HealthFile::new(&bootstrap.health_file));
    let worker = Worker::new(
        config,
        plan,
        work_source,
        artifacts,
        engine,
        authorizer,
        publisher,
        audit,
        worker_identity,
    )?
    .with_health(health);
    Ok(Arc::new(worker))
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
