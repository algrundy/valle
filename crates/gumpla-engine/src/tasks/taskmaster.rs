use anyhow::Result;
use tokio::{
    sync::mpsc,
    time::{self, Duration},
};
use tracing::info;

use crate::messages::EngineCommand;

pub async fn run_taskmaster(extract_tx: mpsc::Sender<EngineCommand>) -> Result<()> {
    info!("taskmaster started");

    let mut ticker = time::interval(Duration::from_secs(30));

    loop {
        ticker.tick().await;

        discover_work(&extract_tx).await?;
    }
}

async fn discover_work(extract_tx: &mpsc::Sender<EngineCommand>) -> Result<()> {
    let jobs = vec![];

    for job in jobs {
        extract_tx.send(job).await?;
    }

    Ok(())
}
