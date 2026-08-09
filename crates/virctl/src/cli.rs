use std::path::PathBuf;

use clap::{Args, Parser, Subcommand};

use crate::{
    Backend, ComponentPublish, JobInspect, JsonInput, Operation, ReleaseActivate, SandboxTarget,
};

#[derive(Debug, Parser)]
#[command(name = "virctl", version, about = "Operate Virgil")]
pub struct Cli {
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Build and publish Vact component releases.
    Component(ComponentCommand),
    /// Register and activate component releases in virgild.
    Release(ReleaseCommand),
    /// Validate, publish, and render deployment plans.
    Deployment(DeploymentCommand),
    /// Submit and inspect resolved work.
    Job(JobCommand),
    /// Manage the local integration sandbox.
    Sandbox(SandboxCommand),
}

#[derive(Debug, Args)]
pub struct ComponentCommand {
    #[command(subcommand)]
    command: ComponentAction,
}

#[derive(Debug, Subcommand)]
enum ComponentAction {
    Publish(ComponentPublishArgs),
}

#[derive(Debug, Args)]
struct ComponentPublishArgs {
    #[arg(long)]
    wasm: PathBuf,
    #[arg(long)]
    component_id: String,
    #[arg(long)]
    version: String,
    #[arg(long)]
    abi: String,
    #[arg(long = "input")]
    input_contracts: Vec<String>,
    #[arg(long = "output")]
    output_contracts: Vec<String>,
    #[arg(long = "capability")]
    capabilities: Vec<String>,
}

#[derive(Debug, Args)]
pub struct ReleaseCommand {
    #[command(subcommand)]
    command: ReleaseAction,
}

#[derive(Debug, Subcommand)]
enum ReleaseAction {
    Register(JsonArgs),
    Activate {
        component_id: String,
        version: String,
    },
}

#[derive(Debug, Args)]
pub struct DeploymentCommand {
    #[command(subcommand)]
    command: DeploymentAction,
}

#[derive(Debug, Subcommand)]
enum DeploymentAction {
    Validate(JsonArgs),
    Apply(JsonArgs),
    Compose(JsonArgs),
}

#[derive(Debug, Args)]
pub struct JobCommand {
    #[command(subcommand)]
    command: JobAction,
}

#[derive(Debug, Subcommand)]
enum JobAction {
    Submit(JsonArgs),
    Inspect { job_id: String },
}

#[derive(Debug, Args)]
pub struct SandboxCommand {
    #[command(subcommand)]
    command: SandboxAction,
}

#[derive(Debug, Subcommand)]
enum SandboxAction {
    Up(SandboxArgs),
    Down(SandboxArgs),
    Status(SandboxArgs),
}

#[derive(Debug, Clone, Args)]
struct JsonArgs {
    /// JSON file. Omit it to consume one document from standard input.
    #[arg(long)]
    file: Option<PathBuf>,
}

#[derive(Debug, Clone, Args)]
struct SandboxArgs {
    #[arg(long, default_value = "sandbox/compose.yaml")]
    compose_file: PathBuf,
}

impl Cli {
    pub fn operation(self) -> Operation {
        match self.command {
            Command::Component(command) => match command.command {
                ComponentAction::Publish(args) => Operation::ComponentPublish(ComponentPublish {
                    wasm: args.wasm,
                    component_id: args.component_id,
                    version: args.version,
                    abi: args.abi,
                    input_contracts: args.input_contracts,
                    output_contracts: args.output_contracts,
                    capabilities: args.capabilities,
                }),
            },
            Command::Release(command) => match command.command {
                ReleaseAction::Register(args) => Operation::ReleaseRegister(json(args)),
                ReleaseAction::Activate {
                    component_id,
                    version,
                } => Operation::ReleaseActivate(ReleaseActivate {
                    component_id,
                    version,
                }),
            },
            Command::Deployment(command) => match command.command {
                DeploymentAction::Validate(args) => Operation::DeploymentValidate(json(args)),
                DeploymentAction::Apply(args) => Operation::DeploymentApply(json(args)),
                DeploymentAction::Compose(args) => Operation::DeploymentRenderCompose(json(args)),
            },
            Command::Job(command) => match command.command {
                JobAction::Submit(args) => Operation::JobSubmit(json(args)),
                JobAction::Inspect { job_id } => Operation::JobInspect(JobInspect { job_id }),
            },
            Command::Sandbox(command) => match command.command {
                SandboxAction::Up(args) => Operation::SandboxUp(sandbox(args)),
                SandboxAction::Down(args) => Operation::SandboxDown(sandbox(args)),
                SandboxAction::Status(args) => Operation::SandboxStatus(sandbox(args)),
            },
        }
    }
}

pub async fn dispatch(cli: Cli, backend: &dyn Backend) -> anyhow::Result<serde_json::Value> {
    backend.execute(cli.operation()).await
}

fn json(args: JsonArgs) -> JsonInput {
    JsonInput { path: args.file }
}

fn sandbox(args: SandboxArgs) -> SandboxTarget {
    SandboxTarget {
        compose_file: args.compose_file,
    }
}
