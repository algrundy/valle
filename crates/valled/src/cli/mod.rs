//! Local/admin command line for exercising the daemon's real submission
//! inbox. The CLI only submits and observes; the daemon remains the only
//! component that compiles and plans.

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
