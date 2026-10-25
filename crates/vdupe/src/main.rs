use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use vdupe::{
    fetch::{Authority, FetchBatch, MAX_ENVELOPE_BYTES},
    page::PageAuthority,
    postgres::FetchStore,
};

#[derive(Parser)]
#[command(
    about = "Durable fetch admission: cross-run Solana dedupe and observation-scoped page fetches"
)]
struct Args {
    /// Solana fetch authority. Required by every command except `page`.
    #[arg(long, env = "VDUPE_AUTHORITY_FILE")]
    authority: Option<std::path::PathBuf>,
    /// Page-fetch authority. Required by `page` commands.
    #[arg(long, env = "VDUPE_PAGE_AUTHORITY_FILE")]
    page_authority: Option<std::path::PathBuf>,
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
    /// Apply PostgreSQL migrations (Solana and page ledgers). Safe to repeat.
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
    /// Observation-scoped page-fetch admission (see README "Page fetches").
    Page {
        #[command(subcommand)]
        command: PageCommand,
    },
}

#[derive(Subcommand)]
enum PageCommand {
    /// Validate a submission and print its fetch keys without contacting services.
    Check { file: std::path::PathBuf },
    /// Explicitly create vdupe's file-backed page streams (not done by serve).
    InitStreams,
    /// Run submission, receipt and failure consumers plus the page outbox relay.
    Serve,
    /// Sign a submission with a producer key file and publish it (local producer stand-in).
    Submit {
        file: std::path::PathBuf,
        #[arg(long, env = "VDUPE_PRODUCER_KEY_FILE")]
        producer_key_file: std::path::PathBuf,
    },
    /// Show admission, publication, receipt and failure state for one fetch key.
    Status { key: String },
    /// Count admitted/published/completed/failed page fetches in the namespace.
    Summary,
    /// Requeue a failed or lost (not completed) page fetch with a new generation.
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
    if let Command::Page { command } = args.command {
        let path = args
            .page_authority
            .context("VDUPE_PAGE_AUTHORITY_FILE / --page-authority is required")?;
        let authority: PageAuthority = serde_json::from_slice(&tokio::fs::read(&path).await?)
            .context("parse page authority file")?;
        let nats = NatsArgs {
            url: args.nats_url,
            credentials_file: args.nats_credentials_file,
            token: args.nats_token,
            allow_insecure_local: args.allow_insecure_local,
        };
        return page_main(command, authority, args.database_url, nats).await;
    }
    if matches!(args.command, Command::Migrate) {
        // Migrations cover both ledgers and need no route authority.
        let url = args
            .database_url
            .as_deref()
            .context("DATABASE_URL is required")?;
        return FetchStore::connect(url).await?.migrate().await;
    }
    let authority_path = args
        .authority
        .context("VDUPE_AUTHORITY_FILE / --authority is required")?;
    let authority: Authority = serde_json::from_slice(&tokio::fs::read(&authority_path).await?)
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

struct NatsArgs {
    url: String,
    credentials_file: Option<String>,
    token: Option<String>,
    allow_insecure_local: bool,
}

impl NatsArgs {
    async fn connect(self) -> Result<async_nats::jetstream::Context> {
        vdupe::nats::connect(
            &self.url,
            self.credentials_file.as_deref(),
            self.token,
            self.allow_insecure_local,
        )
        .await
    }
}

async fn page_main(
    command: PageCommand,
    authority: PageAuthority,
    database_url: Option<String>,
    nats: NatsArgs,
) -> Result<()> {
    authority.validate()?;
    let read_submission = |file: std::path::PathBuf| async move {
        let bytes = tokio::fs::read(&file).await?;
        anyhow::ensure!(
            bytes.len() <= vcapture::page::MAX_SUBMISSION_BYTES,
            "submission file too large"
        );
        let submission: vcapture::page::PageFetchSubmission = serde_json::from_slice(&bytes)?;
        submission.validate()?;
        Ok::<_, anyhow::Error>(submission)
    };
    match command {
        PageCommand::Check { file } => {
            let submission = read_submission(file).await?;
            anyhow::ensure!(
                authority.producers.contains_key(&submission.producer_id),
                "unknown producer"
            );
            for job in &submission.jobs {
                println!("{}", authority.key(job)?);
            }
            return Ok(());
        }
        PageCommand::InitStreams => {
            let js = nats.connect().await?;
            return vdupe::page_nats::init_page_streams(&js, &authority).await;
        }
        PageCommand::Submit {
            file,
            producer_key_file,
        } => {
            let submission = read_submission(file).await?;
            let key = tokio::fs::read(&producer_key_file)
                .await
                .context("read producer key file")?;
            // Publish compact bytes; the signature covers exactly these bytes.
            let payload = serde_json::to_vec(&submission)?;
            let signature = vcapture::page::sign_submission(key.trim_ascii(), &payload)?;
            let mut headers = async_nats::HeaderMap::new();
            headers.insert(vcapture::page::SIGNATURE_HEADER, signature.as_str());
            let js = nats.connect().await?;
            js.publish_with_headers(authority.input_subject.clone(), headers, payload.into())
                .await?
                .await?;
            for job in &submission.jobs {
                println!("{}", authority.key(job)?);
            }
            eprintln!("page submission durably published; inspect `vdupe page status <key>`");
            return Ok(());
        }
        _ => {}
    }
    let store = FetchStore::connect(
        database_url
            .as_deref()
            .context("DATABASE_URL is required")?,
    )
    .await?;
    match command {
        PageCommand::Serve => {
            let loaded = authority.load()?;
            let js = nats.connect().await?;
            vdupe::page_nats::run_pages(store, loaded, js).await?;
        }
        PageCommand::Status { key } => println!(
            "{}",
            serde_json::to_string_pretty(&store.page_status(&key).await?)?
        ),
        PageCommand::Summary => println!(
            "{}",
            serde_json::to_string_pretty(&store.page_summary(&authority.namespace).await?)?
        ),
        PageCommand::Retry { key } => println!("{}", store.retry_page(&authority, &key).await?),
        _ => unreachable!(),
    }
    Ok(())
}
