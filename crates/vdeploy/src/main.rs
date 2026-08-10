use std::io::{self, Read};

use clap::{Args, Parser, Subcommand, ValueEnum};
use vdeploy::{
    compile,
    compose::{self, ComposeOptions, WorkerMode},
    plan::VactDevPlan,
    publish::{self, MinioConfig},
};

#[derive(Parser)]
#[command(name = "vdeploy", about = "Compile and publish Virgil deployments")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Validate and canonicalize a deployment plan read from standard input.
    Validate,
    /// Emit the narrow CSV-to-JSON Vact development plan.
    VactPlan(VactPlanArgs),
    /// Publish a validated, content-addressed plan from standard input to MinIO.
    Publish(PublishArgs),
    /// Render a deterministic local Compose stack for a plan read from standard input.
    Compose(ComposeArgs),
    /// Consume immutable subsystem manifests and materialize worker descriptions.
    Controller(ControllerArgs),
}

#[derive(Args, Default)]
struct VactPlanArgs {
    #[arg(long, default_value = "csv-demo")]
    subsystem: String,
    #[arg(long, default_value = "virgil.csv-to-json")]
    component: String,
    #[arg(long, default_value = "0.1.0")]
    version: String,
}

#[derive(Args)]
struct PublishArgs {
    #[arg(long, env = "MINIO_ENDPOINT")]
    endpoint: String,
    #[arg(long, env = "VDEPLOY_PLAN_BUCKET", default_value = "virgil-plans")]
    bucket: String,
    #[arg(long, env = "MINIO_REGION", default_value = "us-east-1")]
    region: String,
    #[arg(long, env = "MINIO_ACCESS_KEY", hide_env_values = true)]
    access_key: String,
    #[arg(long, env = "MINIO_SECRET_KEY", hide_env_values = true)]
    secret_key: String,
    #[arg(long, env = "MINIO_ALLOW_HTTP", default_value_t = false)]
    allow_http: bool,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum Mode {
    Check,
    Run,
}

#[derive(Args)]
struct ComposeArgs {
    #[arg(long, default_value = "virgil-plans")]
    plan_bucket: String,
    #[arg(long, default_value = "virgil/vworker:dev")]
    worker_image: String,
    #[arg(long, value_enum, default_value = "check")]
    worker_mode: Mode,
}

#[derive(Args)]
struct ControllerArgs {
    #[arg(long, env = "NATS_URL", default_value = "nats://127.0.0.1:4222")]
    nats_url: String,
    #[arg(long, env = "MINIO_ENDPOINT")]
    endpoint: String,
    #[arg(long, env = "VIRGIL_SYSTEM_BUCKET", default_value = "virgil-systems")]
    bucket: String,
    #[arg(long, env = "MINIO_REGION", default_value = "us-east-1")]
    region: String,
    #[arg(long, env = "MINIO_ACCESS_KEY", hide_env_values = true)]
    access_key: String,
    #[arg(long, env = "MINIO_SECRET_KEY", hide_env_values = true)]
    secret_key: String,
    #[arg(long, env = "MINIO_ALLOW_HTTP", default_value_t = false)]
    allow_http: bool,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    match Cli::parse().command {
        Command::Validate => {
            let compiled = compile(&stdin()?)?;
            println!("{}", serde_json::to_string_pretty(&compiled.plan)?);
        }
        Command::VactPlan(args) => {
            let plan = VactDevPlan {
                subsystem_id: args.subsystem,
                component_id: args.component,
                component_version: args.version,
                ..Default::default()
            }
            .build()?;
            println!("{}", serde_json::to_string_pretty(&plan)?);
        }
        Command::Publish(args) => {
            let compiled = compile(&stdin()?)?;
            let config = MinioConfig {
                endpoint: args.endpoint,
                bucket: args.bucket,
                region: args.region,
                access_key: args.access_key,
                secret_key: args.secret_key,
                allow_http: args.allow_http,
            };
            let store = publish::minio_store(&config)?;
            let reference = publish::publish(store.as_ref(), &compiled, &config.bucket).await?;
            println!("{}", serde_json::to_string_pretty(&reference)?);
        }
        Command::Compose(args) => {
            let compiled = compile(&stdin()?)?;
            let reference = compiled.reference("primary", &args.plan_bucket);
            let options = ComposeOptions {
                worker_image: args.worker_image,
                worker_mode: match args.worker_mode {
                    Mode::Check => WorkerMode::Check,
                    Mode::Run => WorkerMode::Run,
                },
            };
            print!("{}", compose::render(&reference, &options)?);
        }
        Command::Controller(args) => {
            let config = MinioConfig {
                endpoint: args.endpoint,
                bucket: args.bucket.clone(),
                region: args.region,
                access_key: args.access_key,
                secret_key: args.secret_key,
                allow_http: args.allow_http,
            };
            let store = publish::minio_store(&config)?;
            let client = async_nats::connect(args.nats_url).await?;
            vdeploy::controller::run(client, store.into(), args.bucket).await?;
        }
    }
    Ok(())
}

fn stdin() -> anyhow::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    io::stdin().read_to_end(&mut bytes)?;
    Ok(bytes)
}
