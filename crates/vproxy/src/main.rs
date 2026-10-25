use anyhow::Result;
use clap::{Parser, Subcommand};

#[derive(Parser)]
#[command(
    about = "Policy-bound Pingora egress that executes admitted page fetches and stages capture evidence"
)]
struct Args {
    #[arg(long, env = "VPROXY_CONFIG")]
    config: std::path::PathBuf,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Validate configuration, secrets and templates; probe staging and broker streams.
    Check,
    /// Run the egress proxy, capture worker and readiness endpoint until SIGTERM
    /// (graceful drain) or SIGINT (fast stop).
    Run,
}

fn main() -> Result<()> {
    vproxy::init_logging("vproxy=info,pingora=warn", std::io::stderr)?;
    let args = Args::parse();
    let loaded = vproxy::config::load(&args.config)?;
    match args.command {
        Command::Check => {
            let runtime = tokio::runtime::Runtime::new()?;
            runtime.block_on(async {
                let deps = vproxy::Dependencies::production(&loaded)?;
                vproxy::check(loaded, deps).await
            })?;
            println!("vproxy configuration, staging store and broker streams are usable");
        }
        Command::Run => {
            // Pingora owns its runtimes and signal handling; build outside any runtime.
            let deps = vproxy::Dependencies::production(&loaded)?;
            let (server, _handles) = vproxy::build_server(loaded, deps)?;
            server.run(pingora::server::RunArgs::default());
        }
    }
    Ok(())
}
