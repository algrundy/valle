//! Local/admin command line for exercising the daemon's real submission
//! inbox. The CLI only submits and observes; the daemon remains the only
//! component that compiles and plans.

pub mod accept;
pub mod local;
pub mod ingress;
pub mod reconcile;
pub mod release;
pub mod schedule;
pub mod service_key;
pub mod status;
pub mod submit;
pub mod transform;
pub mod undeploy;
pub mod workflow;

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
    /// DEVELOPMENT: deploy, inspect, and stop a single local Sact process.
    #[command(subcommand)]
    Local(local::LocalCommand),
    /// Submit a Valang source file to the daemon's inbox.
    Submit(SubmitArgs),
    /// Inspect one submission's status and planned topology.
    Status(StatusArgs),
    /// Register and activate signed component releases.
    #[command(subcommand)]
    Release(ReleaseCommand),
    /// Schedule one unit of initial work against a deployed system.
    Schedule(ScheduleArgs),
    /// Register, activate, and inspect operator-owned transform definitions.
    #[command(subcommand)]
    Transform(TransformCommand),
    /// Run the end-to-end acceptance check against a live stack.
    Acceptance(AcceptanceArgs),
    /// Stop a deployed world and remove its runtime instances, updating PostgreSQL.
    Undeploy(UndeployArgs),
    /// Reconcile live container state against recorded PostgreSQL status.
    Reconcile(ReconcileArgs),
    /// Print the pinned workflow plan of a world's active deployment
    /// (read-only; the exact plan `schedule` embeds and Vroster must load).
    WorkflowPlan(WorkflowPlanArgs),
    /// DEVELOPMENT ingress: upload a verified local original to MinIO and
    /// print its TypedObjectRef, or verify a stored ObjectRef. Not VAPI.
    #[command(subcommand)]
    DevIngress(ingress::IngressCommand),
    /// DEVELOPMENT: generate an age/X25519 service identity for sealing.
    #[command(subcommand)]
    ServiceKey(ServiceKeyCommand),
}

#[derive(Debug, Subcommand)]
pub enum ServiceKeyCommand {
    /// Write a new private identity (0600) and print its public recipient.
    Generate(service_key::ServiceKeyArgs),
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

#[derive(Debug, Subcommand)]
pub enum TransformCommand {
    /// Store one immutable JSON definition revision in a namespace.
    Register(TransformRegisterArgs),
    /// Point a transform id at one registered revision.
    Activate(TransformActivateArgs),
    /// Print the revision a transform id currently resolves to.
    Show(TransformShowArgs),
}

#[derive(Debug, Args)]
pub struct TransformNamespaceArgs {
    /// Tenant that owns the catalog namespace.
    #[arg(long, value_name = "TENANT", value_parser = clap::builder::NonEmptyStringValueParser::new())]
    pub tenant_id: String,
    /// Space within the tenant; a binding is authorized for one space.
    #[arg(long, value_name = "SPACE", value_parser = clap::builder::NonEmptyStringValueParser::new())]
    pub space_id: String,
    /// PostgreSQL connection string.
    #[arg(long, env = "DATABASE_URL", default_value = submit::DEFAULT_DATABASE_URL)]
    pub database_url: String,
}

#[derive(Debug, Args)]
pub struct TransformRegisterArgs {
    /// Path to a JSON transform definition; its exact bytes are stored.
    #[arg(long, value_name = "PATH")]
    pub file: PathBuf,
    #[command(flatten)]
    pub namespace: TransformNamespaceArgs,
    /// Also make this revision the active one for its transform id.
    #[arg(long)]
    pub activate: bool,
    /// Operator identity recorded with the change.
    #[arg(long, env = "VALLED_OPERATOR", default_value = "valled-cli")]
    pub operator: String,
}

#[derive(Debug, Args)]
pub struct TransformActivateArgs {
    #[arg(long, value_name = "ID", value_parser = clap::builder::NonEmptyStringValueParser::new())]
    pub transform_id: String,
    /// A revision already registered for this transform id.
    #[arg(long, value_parser = clap::value_parser!(u32).range(1..))]
    pub revision: u32,
    #[command(flatten)]
    pub namespace: TransformNamespaceArgs,
    /// Operator identity recorded with the change.
    #[arg(long, env = "VALLED_OPERATOR", default_value = "valled-cli")]
    pub operator: String,
}

#[derive(Debug, Args)]
pub struct TransformShowArgs {
    #[arg(long, value_name = "ID", value_parser = clap::builder::NonEmptyStringValueParser::new())]
    pub transform_id: String,
    #[command(flatten)]
    pub namespace: TransformNamespaceArgs,
}

#[derive(Debug, Args)]
pub struct ScheduleArgs {
    /// Path to a JSON work document. See `cli::schedule::WorkFile`.
    #[arg(long, value_name = "PATH")]
    pub file: PathBuf,
    /// PostgreSQL connection string.
    #[arg(long, env = "DATABASE_URL", default_value = submit::DEFAULT_DATABASE_URL)]
    pub database_url: String,
    /// NATS server connection string, used to verify readiness of routed workflows.
    #[arg(long, env = "NATS_URL", default_value = "nats://127.0.0.1:4222")]
    pub nats_url: String,
}

#[derive(Debug, Args)]
pub struct AcceptanceArgs {
    /// Initial work to schedule after stream baselines are captured.
    #[arg(long, value_name = "PATH")]
    pub work_file: PathBuf,
    /// Exact byte length the single result object must have.
    #[arg(long, default_value_t = 145)]
    pub expect_bytes: u64,
    /// Contract the single output must carry.
    #[arg(long, default_value = "records.csv.json")]
    pub expect_contract: String,
    /// Record count both the envelope and result body must contain.
    #[arg(long, default_value_t = 2)]
    pub expect_records: u64,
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

#[derive(Debug, Args)]
pub struct UndeployArgs {
    /// World id to stop and undeploy.
    #[arg(long, value_name = "WORLD_ID", conflicts_with = "deployment_id")]
    pub world_id: Option<String>,
    /// Or a specific deployment to undeploy.
    #[arg(long, value_name = "UUID", conflicts_with = "world_id")]
    pub deployment_id: Option<Uuid>,
    /// PostgreSQL connection string.
    #[arg(long, env = "DATABASE_URL", default_value = submit::DEFAULT_DATABASE_URL)]
    pub database_url: String,
}

#[derive(Debug, Args)]
pub struct WorkflowPlanArgs {
    /// World whose active deployment's plan to print.
    #[arg(long, value_name = "WORLD_ID", value_parser = clap::builder::NonEmptyStringValueParser::new())]
    pub world_id: String,
    /// Fail unless this is the deployment currently active for the world.
    #[arg(long, value_name = "UUID")]
    pub deployment_id: Option<Uuid>,
    /// PostgreSQL connection string.
    #[arg(long, env = "DATABASE_URL", default_value = submit::DEFAULT_DATABASE_URL)]
    pub database_url: String,
}

#[derive(Debug, Args)]
pub struct ReconcileArgs {
    /// Optional world id to scope reconciliation to.
    #[arg(long, value_name = "WORLD_ID")]
    pub world_id: Option<String>,
    /// Optional deployment id to scope reconciliation to.
    #[arg(long, value_name = "UUID")]
    pub deployment_id: Option<Uuid>,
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
