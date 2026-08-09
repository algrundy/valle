use clap::Parser;
use virctl::{Cli, EmitBackend, dispatch};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let output = dispatch(Cli::parse(), &EmitBackend).await?;
    println!("{}", serde_json::to_string_pretty(&output)?);
    Ok(())
}
