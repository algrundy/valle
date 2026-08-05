use anyhow::Result;
use tokio::task::JoinSet;
use tracing::info;

use crate::runtime::{
    channels,
    config::EngineConfig,
    tasks::{api, ner, writer},
};

pub struct Engine {
    config: EngineConfig,
}

impl Engine {
    pub fn new(config: EngineConfig) -> Self {
        Self { config }
    }

    pub async fn run(self) -> Result<()> {
        let (tx, rx) = channels::channels();

        let mut tasks = JoinSet::new();

        tasks.spawn(ner::run_ner_task(
            self.config.clone(),
            rx.extract_rx,
            tx.writer_tx.clone(),
        ));

        tasks.spawn(writer::run_writer_task(self.config.clone(), rx.writer_rx));

        tasks.spawn(api::run_api_task(
            self.config.clone(),
            tx.extract_tx.clone(),
        ));

        info!("gumpla-engine started");

        while let Some(result) = tasks.join_next().await {
            result??;
        }

        Ok(())
    }
}
