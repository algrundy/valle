use anyhow::Result;
use virgild::runtime::config::EngineConfig;
use virgild::runtime::engine::Engine;



#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .init();

    let config = EngineConfig::from_env()?;
    Engine::new(config).run().await
}
