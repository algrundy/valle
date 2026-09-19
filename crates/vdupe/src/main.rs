use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use vdupe::{
    fetch::{Authority, FetchBatch, MAX_ENVELOPE_BYTES},
    postgres::FetchStore,
};

#[derive(Parser)]
#[command(about = "Durable, cross-run Solana fetch deduplication")]
struct Args {
    #[arg(long, env = "VDUPE_AUTHORITY_FILE")]
    authority: std::path::PathBuf,
    #[arg(long, env = "DATABASE_URL", hide_env_values = true)]
    database_url: Option<String>,
    #[arg(
        long,
        env = "NATS_URL",
        default_value = "nats://127.0.0.1:4222",
        hide_env_values = true
    )]
    nats_url: String,
    #[arg(long, env = "NATS_CREDENTIALS_FILE", hide_env_values = true)]
    nats_credentials_file: Option<String>,
    #[arg(long, env = "NATS_TOKEN", hide_env_values = true)]
    nats_token: Option<String>,
    #[arg(long, env = "VDUPE_ALLOW_INSECURE_LOCAL")]
    allow_insecure_local: bool,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Apply PostgreSQL migrations. Safe to repeat.
    Migrate,
    /// Explicitly create file-backed development streams (not done by serve).
    InitStreams,
    /// Run candidate and result consumers plus the durable outbox relay.
    Serve,
    /// Validate an envelope and print deterministic keys without contacting services.
    Check { file: std::path::PathBuf },
    /// Validate then publish a candidate batch; waits for JetStream persistence ACK.
    Submit { file: std::path::PathBuf },
    /// Inspect queued/published/completed state by deterministic fetch key.
    Status { key: String },
    /// Requeue an incomplete fetch after stopping its old worker job.
    Retry { key: String },
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "vdupe=info".into()),
        )
        .init();
    let args = Args::parse();
    let authority: Authority = serde_json::from_slice(&tokio::fs::read(&args.authority).await?)
        .context("parse operator authority file")?;
    authority.validate()?;
    if let Command::Check { file } = &args.command {
        let batch = read_batch(file).await?;
        batch.prepare(&authority)?;
        for candidate in batch.candidates {
            println!("{}", authority.key(&candidate.request)?);
        }
        return Ok(());
    }
    if matches!(args.command, Command::InitStreams | Command::Submit { .. }) {
        let js = vdupe::nats::connect(
            &args.nats_url,
            args.nats_credentials_file.as_deref(),
            args.nats_token,
            args.allow_insecure_local,
        )
        .await?;
        match &args.command {
            Command::InitStreams => vdupe::nats::init_streams(&js, &authority).await?,
            Command::Submit { file } => {
                let batch = read_batch(file).await?;
                batch.prepare(&authority)?;
                js.publish(
                    authority.input_subject.clone(),
                    serde_json::to_vec(&batch)?.into(),
                )
                .await?
                .await?;
                println!("batch durably submitted; inspect service logs/status for admission");
            }
            _ => unreachable!(),
        }
        return Ok(());
    }
    let store = FetchStore::connect(
        args.database_url
            .as_deref()
            .context("DATABASE_URL is required")?,
    )
    .await?;
    match args.command {
        Command::Migrate => store.migrate().await?,
        Command::Status { key } => println!(
            "{}",
            serde_json::to_string_pretty(&store.status(&key).await?)?
        ),
        Command::Retry { key } => println!("{}", store.retry(&authority, &key).await?),
        Command::Serve => {
            let js = vdupe::nats::connect(
                &args.nats_url,
                args.nats_credentials_file.as_deref(),
                args.nats_token,
                args.allow_insecure_local,
            )
            .await?;
            vdupe::nats::run(store, authority, js).await?;
        }
        _ => unreachable!(),
    }
    Ok(())
}

async fn read_batch(file: &std::path::Path) -> Result<FetchBatch> {
    anyhow::ensure!(
        tokio::fs::metadata(file).await?.len() <= MAX_ENVELOPE_BYTES as u64,
        "batch file too large"
    );
    let bytes = tokio::fs::read(file).await?;
    anyhow::ensure!(bytes.len() <= MAX_ENVELOPE_BYTES, "batch file too large");
    Ok(serde_json::from_slice(&bytes)?)
}
