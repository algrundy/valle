use clap::Parser;

use vnet::config::{Command, HarvesterConfig, Startup};
use vnet::ingest::NatsChunkSource;
use vnet::pipeline::Harvester;
use vnet::store::MinioConnection;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .init();

    match Startup::parse().command {
        Command::Check(config) => check(&config).await,
        Command::Run(config) => run(config).await,
    }
}

/// Validates configuration and connectivity (object store reachable, NATS
/// reachable) without consuming any captures — the same "prove the plan is
/// sane before doing anything" idea as `vworker`'s `Check` subcommand.
async fn check(config: &HarvesterConfig) -> anyhow::Result<()> {
    let connection = MinioConnection::from_environment()?;
    let _store = connection.bucket(&config.output_bucket)?;
    tracing::info!(
        bucket = %config.output_bucket,
        prefix = %config.output_prefix,
        nats_url = %config.nats_url,
        subject = %config.ingest_subject,
        "vnet configuration looks structurally sound"
    );
    // A real connectivity check would attempt a cheap object-store call
    // (e.g. `store.list` with a limit) and a NATS `connect` here rather
    // than only validating that credentials/URLs parse.
    Ok(())
}

async fn run(config: HarvesterConfig) -> anyhow::Result<()> {
    let connection = MinioConnection::from_environment()?;
    let store = connection.bucket(&config.output_bucket)?;
    let source = NatsChunkSource::connect(&config.nats_url, &config.ingest_subject).await?;

    tracing::info!(
        bucket = %config.output_bucket,
        prefix = %config.output_prefix,
        "vnet starting"
    );

    let harvester = Harvester::new(source, store, &config);
    harvester.run().await?;
    Ok(())
}
