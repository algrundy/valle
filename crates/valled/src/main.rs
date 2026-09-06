use std::time::Duration;

use clap::Parser as _;
use sqlx::postgres::PgPoolOptions;
use tokio::sync::watch;
use valled::{
    cli::{Cli, Command},
    daemon::{VDaemon, config::VDaemonConfig},
    data::pgsql::postgres::PostgresRepository,
    deploy::actuate::Deployer,
    proto::deploy::DeploymentConfig,
    transport::{dispatch::OutboxRelay, ingress::IngressPolicy},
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
    let poll_interval = Duration::from_millis(environment_u64("valleD_POLL_MS", 5_000)?);
    let batch_size = environment_i64("valleD_CLAIM_BATCH", 32)?;
    let deployer = Deployer::new(DeploymentConfig::from_environment()?)?;
    let daemon = VDaemon::new(
        repository.clone(),
        VDaemonConfig {
            poll_interval,
            claim_batch_size: batch_size,
        },
        deployer,
    )?;

    let nats_url = std::env::var("NATS_URL").unwrap_or_else(|_| "nats://127.0.0.1:4222".into());
    let relay = OutboxRelay::new(repository, async_nats::connect(nats_url).await?, 100)?;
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

fn environment_u64(name: &str, default: u64) -> anyhow::Result<u64> {
    Ok(std::env::var(name).map_or(Ok(default), |value| value.parse())?)
}

fn environment_i64(name: &str, default: i64) -> anyhow::Result<i64> {
    Ok(std::env::var(name).map_or(Ok(default), |value| value.parse())?)
}
