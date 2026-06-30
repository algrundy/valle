mod config;
mod engine;
mod key;

use anyhow::Result;
use clap::{Parser, Subcommand};

#[derive(Parser)]
#[command(name = "gumpla-pad")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    Run { config: String },
}

fn main() -> Result<()> {
    let cli = Cli::parse();

    match cli.command {
        Command::Run { config } => {
            let cfg = config::PadConfig::from_path(config)?;
            engine::run(cfg)?;
        }
    }

    Ok(())
}
