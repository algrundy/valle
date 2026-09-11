use std::{sync::Arc, time::Duration};

use clap::Parser as _;
use sqlx::postgres::PgPoolOptions;
use tokio::sync::watch;
use valled::{
    cli::{Cli, Command, ReleaseCommand},
    daemon::{VDaemon, config::VDaemonConfig},
    data::pgsql::postgres::PostgresRepository,
    deploy::{
        actuate::Deployer,
        runtime::{
            PlanOnlyActuator, RuntimeActuator,
            docker::{DockerActuator, DockerRuntimeConfig},
        },
    },
    proto::deploy::DeploymentConfig,
    transport::{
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
        Some(Command::Acceptance(args)) => valled::cli::accept::run(&args).await,
        Some(Command::Undeploy(args)) => valled::cli::undeploy::run(&args).await,
        Some(Command::Reconcile(args)) => valled::cli::reconcile::run(&args).await,
    }
}

async fn run_daemon() -> anyhow::Result<()> {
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
    let deployer = Deployer::new(DeploymentConfig::from_environment()?)?;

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
    .with_runtime_events(runtime_consumer, deadlines);

    let relay = OutboxRelay::new(repository, jetstream.client(), 100)?;
    let (shutdown_tx, shutdown_rx) = watch::channel(false);

    let daemon_task = tokio::spawn({
        let database_url = database_url.clone();
        async move { daemon.run(&database_url, shutdown_rx).await }
    });

    let relay_task = tokio::spawn(async move { relay.run(Duration::from_millis(250)).await });

    tracing::info!("valled internal daemon started");

    tokio::signal::ctrl_c().await?;

    shutdown_tx.send(true).ok();

    daemon_task.await??;

    relay_task.abort();

    Ok(())
}

/// Selects the runtime that makes published plans real.
///
/// `docker` is the default because a daemon that plans but never launches is
/// exactly the gap this exists to close; `plan-only` remains available for
/// environments with no local runtime, and says so in the recorded runner
/// status rather than looking like a silent success.
async fn actuator() -> anyhow::Result<Arc<dyn RuntimeActuator>> {
    match std::env::var("VALLE_RUNTIME")
        .unwrap_or_else(|_| "docker".into())
        .as_str()
    {
        "docker" => {
            let config = DockerRuntimeConfig::from_environment()?;
            tracing::info!(
                network = %config.network,
                nats = %config.container_nats_url,
                "using the local Docker runtime actuator"
            );
            Ok(Arc::new(DockerActuator::connect(config).await?))
        }
        "plan-only" | "none" => {
            tracing::warn!("no runtime actuator: plans will be published but nothing will run");
            Ok(Arc::new(PlanOnlyActuator))
        }
        value => anyhow::bail!("unknown VALLE_RUNTIME `{value}`; expected `docker` or `plan-only`"),
    }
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
