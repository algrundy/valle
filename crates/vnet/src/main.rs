use clap::Parser;
use futures_util::StreamExt;
use object_store::{ObjectStore, ObjectStoreExt, path::Path as ObjectPath};

use vnet::config::{Command, HarvesterConfig, Startup};
use vnet::pipeline::Harvester;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "vnet=info".into()),
        )
        .init();

    match Startup::parse().command {
        Command::Check(config) => check(&config).await,
        Command::InitStreams(config) => {
            let js = vnet::ingest::connect(&config).await?;
            vnet::ingest::init_streams(&js, &config).await
        }
        Command::Run(config) => run(config).await,
    }
}

/// Live check: broker streams exist with durable settings, the staging store
/// is readable, and the evidence store accepts a write/read/delete probe.
async fn check(config: &HarvesterConfig) -> anyhow::Result<()> {
    config.validate()?;
    let js = vnet::ingest::connect(config).await?;
    for subject in [
        &config.capture_subject,
        &config.receipt_subject,
        &config.dead_letter_subject,
    ] {
        vnet::ingest::verify_stream(&js, subject).await?;
    }
    let staging = vnet::store::open(&config.staging_url)?;
    if let Some(Err(error)) = staging.list(None).next().await {
        anyhow::bail!("staging store is not readable: {error}");
    }
    let output = vnet::store::open(&config.output_url)?;
    probe(output.as_ref(), &config.index_prefix).await?;
    println!("vnet broker streams, staging store and evidence store are usable");
    Ok(())
}

async fn probe(store: &dyn ObjectStore, prefix: &str) -> anyhow::Result<()> {
    let path = ObjectPath::from(format!(
        "{}/probes/{}.probe",
        prefix.trim_matches('/'),
        uuid::Uuid::now_v7()
    ));
    store
        .put(&path, bytes::Bytes::from_static(b"vnet").into())
        .await?;
    let read = store.get(&path).await?.bytes().await?;
    store.delete(&path).await?;
    anyhow::ensure!(
        read.as_ref() == b"vnet",
        "evidence probe read back different bytes"
    );
    Ok(())
}

async fn run(config: HarvesterConfig) -> anyhow::Result<()> {
    config.validate()?;
    let staging = vnet::store::open(&config.staging_url)?;
    let output = vnet::store::open(&config.output_url)?;
    let js = vnet::ingest::connect(&config).await?;
    let shutdown = async {
        let mut terminate =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
                .expect("install SIGTERM handler");
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            _ = terminate.recv() => {}
        }
    };
    Harvester::new(config, js, staging, output)
        .run(shutdown)
        .await
}
