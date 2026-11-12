use std::{sync::Arc, time::Duration};

use clap::Parser as _;
use sqlx::postgres::PgPoolOptions;
use tokio::sync::watch;
use valled::{
    cli::{Cli, Command, ReleaseCommand, TransformCommand},
    daemon::{VDaemon, config::VDaemonConfig},
    data::pgsql::postgres::PostgresRepository,
    deploy::{
        actuate::Deployer,
        runtime::{K3sActuator, K3sRuntimeConfig, RuntimeActuator},
        security::aux::service_security_from_environment,
    },
    missions::{
        coordinator::MissionCoordinator,
        observe::{KvStopSignals, OutcomeObserver},
        store::MissionStore,
    },
    proto::deploy::DeploymentConfig,
    service::{ControlPlane, workflow::NatsWorkflowReadiness},
    transport::{
        admissions::{AdmissionConsumer, ensure_admission_topology},
        dispatch::OutboxRelay,
        ingress::IngressPolicy,
        runtime_events::{
            DeadlineMonitor, RuntimeEventConsumer, RuntimeEventsConfig,
            ensure_runtime_events_topology,
        },
    },
};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .with_writer(std::io::stderr)
        .init();

    match Cli::parse().command {
        // No subcommand runs the daemon, exactly as before; `run` names it.
        None | Some(Command::Run) => run_daemon().await,
        Some(Command::Submit(args)) => valled::cli::submit::run(&args).await,
        Some(Command::Status(args)) => valled::cli::status::run(&args).await,
        Some(Command::Release(ReleaseCommand::Register(args))) => {
            valled::cli::release::register(&args).await
        }
        Some(Command::Release(ReleaseCommand::Activate(args))) => {
            valled::cli::release::activate(&args).await
        }
        Some(Command::Schedule(args)) => valled::cli::schedule::run(&args).await,
        Some(Command::Transform(TransformCommand::Register(args))) => {
            valled::cli::transform::register(&args).await
        }
        Some(Command::Transform(TransformCommand::Activate(args))) => {
            valled::cli::transform::activate(&args).await
        }
        Some(Command::Transform(TransformCommand::Show(args))) => {
            valled::cli::transform::show(&args).await
        }
        Some(Command::Acceptance(args)) => valled::cli::accept::run(&args).await,
        Some(Command::Undeploy(args)) => valled::cli::undeploy::run(&args).await,
        Some(Command::Reconcile(args)) => valled::cli::reconcile::run(&args).await,
        Some(Command::WorkflowPlan(args)) => valled::cli::workflow::run(&args).await,
        Some(Command::DevIngress(command)) => valled::cli::ingress::run(&command).await,
        Some(Command::ServiceKey(valled::cli::ServiceKeyCommand::Generate(args))) => {
            valled::cli::service_key::generate(&args)
        }
    }
}

async fn run_daemon() -> anyhow::Result<()> {
    let ready_file = std::env::var_os("VALLED_READY_FILE").map(std::path::PathBuf::from);
    if let Some(path) = &ready_file {
        match tokio::fs::remove_file(path).await {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
    }
    let ingress = IngressPolicy::from_environment()?;

    if ingress == IngressPolicy::InsecureDevelopmentOpenTcp {
        tracing::warn!(
            "INSECURE DEVELOPMENT MODE: open TCP ingress is enabled; do not use in production"
        );
    }

    let database_url =
        std::env::var("DATABASE_URL").unwrap_or_else(|_| "http://127.0.0.1:5432".into());

    let pool = PgPoolOptions::new()
        .max_connections(10)
        .connect(&database_url)
        .await?;

    sqlx::migrate!().run(&pool).await?;

    let repository = PostgresRepository::new(pool);
    let submission_recovery_interval =
        Duration::from_millis(environment_u64("VALLED_POLL_MS", 5_000)?);
    let reconciliation_interval =
        optional_interval_seconds("VALLED_RECONCILIATION_INTERVAL_SECONDS", 30)?;
    let batch_size = environment_i64("VALLED_CLAIM_BATCH", 32)?;
    let activation_timeout =
        Duration::from_secs(environment_u64("VALLED_ACTIVATION_TIMEOUT_SECONDS", 60)?);
    // Transform bindings are checked against the catalog before any plan is
    // published; the same repository rechecks them at promotion.
    let mut deployer = Deployer::new(DeploymentConfig::from_environment()?)?
        .with_transform_catalog(Arc::new(repository.clone()));
    if let Some(security) = service_security_from_environment()? {
        deployer = deployer.with_service_security(security);
    }

    // One NATS client/JetStream context for the process, shared (via cloned
    // handles) by the outbox relay and the runtime-events consumer, rather
    // than reconnecting per use.
    let nats_url = std::env::var("NATS_URL").unwrap_or_else(|_| "nats://127.0.0.1:4222".into());
    let nats_client = async_nats::connect(&nats_url).await?;
    let jetstream = async_nats::jetstream::new(nats_client);

    // Runtime-events topology must exist before any worker is actuated, so
    // a worker's very first `Started` publish always has somewhere durable
    // to land.
    let runtime_events_config = RuntimeEventsConfig::from_environment()?;
    let runtime_events_consumer =
        ensure_runtime_events_topology(&jetstream, &runtime_events_config).await?;

    let heartbeat_timeout = Duration::from_secs(environment_u64(
        "VALLED_RUNTIME_HEARTBEAT_TIMEOUT_SECONDS",
        100,
    )?);
    let deadlines = DeadlineMonitor::new(Arc::new(repository.clone()), heartbeat_timeout);
    deadlines.hydrate().await?;
    let runtime_consumer = Arc::new(RuntimeEventConsumer::new(
        runtime_events_consumer,
        jetstream.clone(),
        repository.clone(),
        Arc::clone(&deadlines),
    ));

    let daemon = VDaemon::new(
        repository.clone(),
        VDaemonConfig {
            submission_recovery_interval,
            reconciliation_interval,
            claim_batch_size: batch_size,
            activation_timeout,
        },
        deployer,
    )?
    .with_actuator(actuator().await?)
    .with_router_readiness(Arc::new(NatsWorkflowReadiness::new(jetstream.clone())))
    .with_runtime_events(runtime_consumer, deadlines);

    // Missions are coordinated here (transitionally, for Nils): from durable
    // rows and durable outcome consumers, so neither a client disconnect nor
    // a Valled restart abandons one.
    let missions = Arc::new(MissionCoordinator::new(
        MissionStore::new(repository.pool().clone()),
        Arc::new(
            ControlPlane::new(Arc::new(repository.clone()))
                .with_readiness(Arc::new(NatsWorkflowReadiness::new(jetstream.clone()))),
        ),
        Arc::new(KvStopSignals::new(jetstream.clone())),
        Duration::from_secs(environment_u64("VALLED_MISSION_STOP_GRACE_SECONDS", 30)?),
    ));
    let mission_interval = Duration::from_millis(environment_u64("VALLED_MISSION_POLL_MS", 500)?);
    let observer = OutcomeObserver::new(jetstream.clone(), Arc::clone(&missions));

    // Routed transform jobs are admitted here so their definition revision is
    // pinned by Valled; the topology must exist before any router publishes.
    let admissions = AdmissionConsumer::new(
        ensure_admission_topology(&jetstream).await?,
        Arc::new(ControlPlane::new(Arc::new(repository.clone()))),
    );

    let relay = OutboxRelay::new(repository, jetstream.client(), 100)?;
    let (shutdown_tx, shutdown_rx) = watch::channel(false);
    let mission_task = tokio::spawn(missions.run(mission_interval, shutdown_rx.clone()));
    let observer_task = tokio::spawn({
        let shutdown = shutdown_rx.clone();
        async move { observer.run(shutdown).await }
    });
    let mut admission_task = tokio::spawn({
        let shutdown = shutdown_rx.clone();
        async move { admissions.run(shutdown).await }
    });

    let mut daemon_task = tokio::spawn({
        let database_url = database_url.clone();
        async move { daemon.run(&database_url, shutdown_rx).await }
    });

    let mut relay_task = tokio::spawn(async move { relay.run(Duration::from_millis(250)).await });

    tracing::info!("valled internal daemon started");

    if let Some(path) = &ready_file {
        tokio::fs::write(path, std::process::id().to_string()).await?;
    }
    let result = tokio::select! {
        result = shutdown() => result,
        result = &mut daemon_task => {
            relay_task.abort();
            result??;
            anyhow::bail!("control-plane task stopped unexpectedly");
        }
        result = &mut relay_task => {
            daemon_task.abort();
            result??;
            anyhow::bail!("dispatch relay stopped unexpectedly");
        }
        result = &mut admission_task => {
            daemon_task.abort();
            relay_task.abort();
            result??;
            anyhow::bail!("admission consumer stopped unexpectedly");
        }
    };
    if let Some(path) = &ready_file {
        let _ = tokio::fs::remove_file(path).await;
    }
    result?;
    shutdown_tx.send(true).ok();
    daemon_task.await??;
    relay_task.abort();
    let _ = admission_task.await;
    let _ = mission_task.await;
    let _ = observer_task.await;

    Ok(())
}

/// Builds the runtime that makes published plans real.
///
/// There is one production runtime. Startup fails loudly when its
/// configuration, `kubectl`, or NATS is unavailable rather than falling back
/// to something that publishes plans and silently starts nothing.
async fn actuator() -> anyhow::Result<Arc<dyn RuntimeActuator>> {
    let config = K3sRuntimeConfig::from_environment()?;
    tracing::info!(
        namespace = %config.namespace,
        kubectl = %config.kubectl_binary,
        nats = %config.kubernetes.nats_url,
        "using the k3s runtime actuator"
    );
    Ok(Arc::new(K3sActuator::connect(config).await?))
}

fn environment_u64(name: &str, default: u64) -> anyhow::Result<u64> {
    Ok(std::env::var(name).map_or(Ok(default), |value| value.parse())?)
}

fn environment_i64(name: &str, default: i64) -> anyhow::Result<i64> {
    Ok(std::env::var(name).map_or(Ok(default), |value| value.parse())?)
}

fn optional_interval_seconds(name: &str, default: u64) -> anyhow::Result<Option<Duration>> {
    let seconds = environment_u64(name, default)?;
    Ok((seconds != 0).then(|| Duration::from_secs(seconds)))
}

async fn shutdown() -> anyhow::Result<()> {
    #[cfg(unix)]
    {
        let mut terminate =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
        tokio::select! { _ = terminate.recv() => {}, result = tokio::signal::ctrl_c() => { result?; } }
    }
    #[cfg(not(unix))]
    tokio::signal::ctrl_c().await?;
    Ok(())
}
