use tracing_subscriber::EnvFilter;
use vapi::{AppState, ServerConfig};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("vapi=info")),
        )
        .init();

    vapi::serve(ServerConfig::from_env()?, AppState::default()).await
}
