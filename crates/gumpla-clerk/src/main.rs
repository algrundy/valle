mod daemon;
mod indexes;
mod schema;
mod search;

use std::{net::SocketAddr, path::PathBuf};

use anyhow::Result;
use daemon::run_daemon;
use indexes::{ClerkConfig, MultiIndex};
use tracing_subscriber::EnvFilter;

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::from_default_env())
        .init();

    let config = ClerkConfig::from_env()?;
    let indexes = MultiIndex::open(config.clone())?;

    tracing::info!(index_root = %config.index_root.display(), "gumpla-clerk starting");

    run_daemon(indexes, config.bind_addr).await
}
