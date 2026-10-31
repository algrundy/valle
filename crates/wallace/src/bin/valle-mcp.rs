use rmcp::{ServiceExt, transport::stdio};
use tracing_subscriber::EnvFilter;
use wallace::{Config, ValleMcp};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("wallace=info")),
        )
        .with_writer(std::io::stderr)
        .with_ansi(false)
        .init();
    let server = ValleMcp::new(Config::from_env()?)?;
    tracing::info!("starting Valle MCP over stdio; no network listener");
    server.serve(stdio()).await?.waiting().await?;
    Ok(())
}
