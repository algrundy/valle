//! Local/admin command line for exercising the daemon's real submission
//! inbox. The CLI only submits and observes; the daemon remains the only
//! component that compiles and plans.

pub mod acceptance;
pub mod release;
pub mod schedule;
pub mod status;
pub mod submit;

use std::path::PathBuf;

use clap::{Args, Parser, Subcommand};
use sqlx::postgres::PgPoolOptions;
use uuid::Uuid;

use crate::data::pgsql::postgres::PostgresRepository;

#[derive(Debug, Parser)]
#[command(
    name = "valled",
    version,
    about = "Valle internal control-plane daemon and local submission inbox"
)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Option<Command>,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Run the internal daemon. This is also the default when no subcommand
    /// is given, so existing deployments keep working.
    Run,
    /// Submit a Valang source file to the daemon's inbox.
    Submit(SubmitArgs),
    /// Inspect one submission's status and planned topology.
    Status(StatusArgs),
    /// Register and activate signed component releases.
    #[command(subcommand)]
    Release(ReleaseCommand),
    /// Schedule one unit of initial work against a deployed system.
    Schedule(ScheduleArgs),
    /// Run the end-to-end acceptance check against a live stack.
    Acceptance(AcceptanceArgs),
}

#[derive(Debug, Subcommand)]
pub enum ReleaseCommand {
    /// Register a signed component release produced by VGate.
    Register(ReleaseRegisterArgs),
    /// Make one registered version the active release for its component.
    Activate(ReleaseActivateArgs),
}

#[derive(Debug, Args)]
pub struct ReleaseRegisterArgs {
    /// Path to a JSON `ComponentRelease` document.
    #[arg(long, value_name = "PATH")]
    pub file: PathBuf,
    /// Also make this version the active release for its component.
    #[arg(long)]
    pub activate: bool,
    /// PostgreSQL connection string.
    #[arg(long, env = "DATABASE_URL", default_value = submit::DEFAULT_DATABASE_URL)]
    pub database_url: String,
}

#[derive(Debug, Args)]
pub struct ReleaseActivateArgs {
    /// Component release id, e.g. `virgil:sec-filing-extractor`.
    #[arg(long, value_name = "ID", value_parser = clap::builder::NonEmptyStringValueParser::new())]
    pub component_id: String,
    /// The registered version to activate.
    #[arg(long, value_name = "VERSION", value_parser = clap::builder::NonEmptyStringValueParser::new())]
    pub version: String,
    /// PostgreSQL connection string.
    #[arg(long, env = "DATABASE_URL", default_value = submit::DEFAULT_DATABASE_URL)]
    pub database_url: String,
}

#[derive(Debug, Args)]
pub struct ScheduleArgs {
    /// Path to a JSON work document. See `cli::schedule::WorkFile`.
    #[arg(long, value_name = "PATH")]
    pub file: PathBuf,
    /// PostgreSQL connection string.
    #[arg(long, env = "DATABASE_URL", default_value = submit::DEFAULT_DATABASE_URL)]
    pub database_url: String,
}

#[derive(Debug, Args)]
pub struct AcceptanceArgs {
    /// The world whose pipeline is being verified.
    #[arg(long, value_name = "ID")]
    pub world_id: String,
    /// The runner (`run-on` pool) whose output subject carries results.
    #[arg(long, value_name = "ID", default_value = "csv")]
    pub runner_id: String,
    /// Bucket holding worker output objects.
    #[arg(long, env = "VWORKER_OUTPUT_BUCKET", default_value = "valle-results")]
    pub output_bucket: String,
    /// Exact byte length the single result object must have.
    #[arg(long, default_value_t = 145)]
    pub expect_bytes: u64,
    /// Substrings every result object must contain, repeatable.
    #[arg(long = "expect-contains", value_name = "TEXT")]
    pub expect_contains: Vec<String>,
    /// How long to wait for a result to appear.
    #[arg(long, value_name = "SECONDS", default_value_t = 60)]
    pub timeout_seconds: u64,
    /// NATS server URL.
    #[arg(long, env = "NATS_URL", default_value = "nats://127.0.0.1:4222")]
    pub nats_url: String,
    /// PostgreSQL connection string.
    #[arg(long, env = "DATABASE_URL", default_value = submit::DEFAULT_DATABASE_URL)]
    pub database_url: String,
}

#[derive(Debug, Args)]
pub struct SubmitArgs {
    /// Path to a UTF-8 Valang source file.
    #[arg(long, value_name = "PATH")]
    pub file: PathBuf,
    /// Caller-chosen idempotency key, scoped to the submitter identity.
    #[arg(long, value_name = "KEY", value_parser = clap::builder::NonEmptyStringValueParser::new())]
    pub idempotency_key: String,
    /// Language profile of the source.
    #[arg(long, default_value = "valle", value_parser = ["valle", "felix"])]
    pub profile: String,
    /// Author plane of the source.
    #[arg(long, default_value = "system", value_parser = ["system", "workspace"])]
    pub author_plane: String,
    /// Tenant the submission is for.
    #[arg(long, default_value = "system")]
    pub tenant_id: String,
    /// Identity recorded as the submitter; scopes the idempotency key.
    #[arg(long, env = "VALLED_SUBMITTED_BY", default_value = "valled-cli")]
    pub submitted_by: String,
    /// Poll until the submission reaches a terminal state, for at most this
    /// many seconds. The wait is always bounded.
    #[arg(long, value_name = "SECONDS", value_parser = clap::value_parser!(u64).range(1..))]
    pub wait_seconds: Option<u64>,
    /// PostgreSQL connection string.
    #[arg(long, env = "DATABASE_URL", default_value = submit::DEFAULT_DATABASE_URL)]
    pub database_url: String,
}

#[derive(Debug, Args)]
pub struct StatusArgs {
    /// The submission to inspect.
    #[arg(long, value_name = "UUID")]
    pub submission_id: Uuid,
    /// PostgreSQL connection string.
    #[arg(long, env = "DATABASE_URL", default_value = submit::DEFAULT_DATABASE_URL)]
    pub database_url: String,
}

/// Connect and bring the schema up to date, exactly as daemon startup does.
pub async fn connect(database_url: &str) -> anyhow::Result<PostgresRepository> {
    let pool = PgPoolOptions::new()
        .max_connections(2)
        .connect(database_url)
        .await?;
    sqlx::migrate!("./migrations").run(&pool).await?;
    Ok(PostgresRepository::new(pool))
}
