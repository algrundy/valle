use std::{
    path::{Path, PathBuf},
    time::Duration,
};

use anyhow::{Context, Result, ensure};
use async_nats::jetstream::{self, stream};
use clap::{Parser, Subcommand};
use vroster::{config::RosterConfig, model::TargetInput, store::RosterStore};

#[derive(Parser)]
#[command(about = "Core target inventory and durable batch scheduler for Valle")]
struct Args {
    #[arg(
        long,
        env = "VROSTER_CONFIG_FILE",
        default_value = "crates/vroster/examples/config.json"
    )]
    config: PathBuf,
    #[arg(long, env = "DATABASE_URL", hide_env_values = true)]
    database_url: Option<String>,
    #[arg(long, env = "NATS_URL", hide_env_values = true)]
    nats_url: Option<String>,
    #[arg(long, env = "NATS_CREDENTIALS_FILE", hide_env_values = true)]
    nats_credentials_file: Option<String>,
    #[arg(long, env = "NATS_TOKEN_FILE", hide_env_values = true)]
    nats_token_file: Option<String>,
    #[arg(long, env = "VROSTER_ALLOW_INSECURE_LOCAL")]
    allow_insecure_local: bool,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Validate the pinned route configuration without contacting dependencies.
    Check,
    /// Apply the PostgreSQL schema.
    Migrate,
    /// Explicit local provisioning; Serve never creates broker streams.
    InitStreams,
    /// Create or update one target from a JSON file.
    Upsert { file: PathBuf },
    /// Inspect target and outbox counts.
    Status,
    /// Claim and publish at most one batch per route.
    PollOnce,
    /// Poll at the configured cadence until SIGTERM or Ctrl-C.
    Serve,
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "vroster=info".into()),
        )
        .init();
    let args = Args::parse();
    let config = load_config(&args.config).await?;
    match &args.command {
        Command::Check => println!("{}", serde_json::to_string_pretty(&config)?),
        Command::Migrate => open_store(&args).await?.migrate().await?,
        Command::Upsert { file } => {
            ensure!(
                tokio::fs::metadata(file).await?.len() <= 8192,
                "target file too large"
            );
            let input: TargetInput = serde_json::from_slice(&tokio::fs::read(file).await?)?;
            let id = open_store(&args)
                .await?
                .upsert(&config.namespace, &config, &input)
                .await?;
            println!("{id}");
        }
        Command::Status => {
            let status = open_store(&args).await?.status(&config.namespace).await?;
            println!("{}", serde_json::to_string_pretty(&status)?);
        }
        Command::InitStreams => {
            let js = connect_nats(&args).await?;
            for (id, route) in &config.routes {
                let identity = format!("{}:{id}", config.namespace);
                let digest = blake3::hash(identity.as_bytes()).to_hex();
                js.get_or_create_stream(stream::Config {
                    name: format!("VROSTER_{}", &digest[..16]),
                    subjects: vec![route.subject.clone()],
                    storage: stream::StorageType::File,
                    discard: stream::DiscardPolicy::New,
                    ..Default::default()
                })
                .await?;
            }
            verify_streams(&js, &config).await?;
        }
        Command::PollOnce => {
            let store = open_store(&args).await?;
            let js = connect_nats(&args).await?;
            verify_streams(&js, &config).await?;
            tick(&store, &js, &config).await?;
            println!(
                "{}",
                serde_json::to_string_pretty(&store.status(&config.namespace).await?)?
            );
        }
        Command::Serve => {
            let store = open_store(&args).await?;
            let js = connect_nats(&args).await?;
            verify_streams(&js, &config).await?;
            serve(&store, &js, &config).await?;
        }
    }
    Ok(())
}

async fn load_config(path: &Path) -> Result<RosterConfig> {
    let config: RosterConfig =
        serde_json::from_slice(&tokio::fs::read(path).await?).context("parse roster config")?;
    config.validate()?;
    Ok(config)
}

async fn open_store(args: &Args) -> Result<RosterStore> {
    let url = args
        .database_url
        .as_deref()
        .context("DATABASE_URL is required")?;
    RosterStore::connect(url).await
}

async fn connect_nats(args: &Args) -> Result<jetstream::Context> {
    let url = args.nats_url.as_deref().context("NATS_URL is required")?;
    ensure!(
        args.nats_credentials_file.is_none() || args.nats_token_file.is_none(),
        "choose NATS_CREDENTIALS_FILE or NATS_TOKEN_FILE"
    );
    let mut options = async_nats::ConnectOptions::new().name("vroster");
    if let Some(path) = &args.nats_credentials_file {
        options = options
            .credentials_file(path)
            .await
            .context("load NATS credentials")?;
    } else if let Some(path) = &args.nats_token_file {
        let token = tokio::fs::read_to_string(path)
            .await
            .context("load NATS token file")?;
        ensure!(!token.trim().is_empty(), "NATS token file is empty");
        options = options.token(token.trim().to_owned());
    } else {
        ensure!(
            args.allow_insecure_local
                && matches!(url, "nats://127.0.0.1:4222" | "nats://localhost:4222"),
            "NATS credentials are required outside explicit local development"
        );
    }
    let client = options
        .connect(url)
        .await
        .map_err(|_| anyhow::anyhow!("NATS connection failed"))?;
    let mut js = jetstream::new(client);
    js.set_timeout(Duration::from_secs(10));
    Ok(js)
}

async fn verify_streams(js: &jetstream::Context, config: &RosterConfig) -> Result<()> {
    for route in config.routes.values() {
        let name = js.stream_by_subject(&route.subject).await?;
        let stream = js.get_stream(name).await?;
        let cfg = &stream.cached_info().config;
        ensure!(
            cfg.storage == stream::StorageType::File,
            "route stream must be file-backed"
        );
        ensure!(
            cfg.max_age.is_zero() && cfg.discard == stream::DiscardPolicy::New,
            "route stream must retain pending jobs without expiry or discard-old eviction"
        );
        ensure!(
            cfg.retention != stream::RetentionPolicy::Interest,
            "interest retention can discard unconsumed jobs"
        );
    }
    Ok(())
}

async fn tick(store: &RosterStore, js: &jetstream::Context, config: &RosterConfig) -> Result<()> {
    for (route_id, route) in &config.routes {
        let claimed = store
            .claim_due(
                &config.namespace,
                config.deployment_id,
                route_id,
                &route.subject,
                config.batch_size,
            )
            .await?;
        let published = store
            .relay_batch(
                &config.namespace,
                route_id,
                &route.subject,
                config.batch_size,
                js,
            )
            .await?;
        if claimed > 0 || published > 0 {
            tracing::info!(route_id, claimed, published, "target batch tick");
        }
    }
    Ok(())
}

async fn serve(store: &RosterStore, js: &jetstream::Context, config: &RosterConfig) -> Result<()> {
    store.ping().await?;
    let mut ticker = tokio::time::interval(Duration::from_secs(config.poll_interval_seconds));
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let stop = shutdown();
    tokio::pin!(stop);
    loop {
        tokio::select! {
            result = &mut stop => { result?; break; }
            _ = ticker.tick() => {
                if let Err(error) = tick(store, js, config).await {
                    tracing::warn!(%error, "target poll failed; retrying on next tick");
                }
            }
        }
    }
    Ok(())
}

async fn shutdown() -> Result<()> {
    #[cfg(unix)]
    {
        let mut terminate =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
        tokio::select! { _ = terminate.recv() => {}, _ = tokio::signal::ctrl_c() => {} }
    }
    #[cfg(not(unix))]
    tokio::signal::ctrl_c().await?;
    Ok(())
}
