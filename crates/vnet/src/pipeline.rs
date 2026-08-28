//! Wires `ChunkSource` -> `CaptureAssembler` -> `warc_record::build_response_record`
//! -> `RowBatchWriter` into the harvester's run loop.

use std::sync::Arc;
use std::time::Duration;

use object_store::ObjectStore;
use tokio::time::MissedTickBehavior;
use tracing::{error, info, warn};

use crate::batch::{CaptureRow, RowBatchWriter};
use crate::capture::CaptureAssembler;
use crate::config::HarvesterConfig;
use crate::error::VnetError;
use crate::ingest::{ChunkSource, IngestEvent};
use crate::warc_record::build_response_record;

pub struct Harvester<S: ChunkSource> {
    source: S,
    assembler: CaptureAssembler,
    batch: RowBatchWriter,
    flush_interval: Duration,
}

impl<S: ChunkSource> Harvester<S> {
    pub fn new(source: S, store: Arc<dyn ObjectStore>, config: &HarvesterConfig) -> Self {
        Self {
            source,
            assembler: CaptureAssembler::new(config.max_capture_bytes),
            batch: RowBatchWriter::new(
                store,
                config.output_prefix.clone(),
                config.batch_max_rows,
                config.batch_max_bytes,
            ),
            flush_interval: Duration::from_secs(config.batch_flush_interval_seconds),
        }
    }

    pub async fn run(mut self) -> Result<(), VnetError> {
        let mut flush_timer = tokio::time::interval(self.flush_interval);
        flush_timer.set_missed_tick_behavior(MissedTickBehavior::Delay);
        flush_timer.tick().await; // first tick fires immediately; skip it

        loop {
            tokio::select! {
                _ = flush_timer.tick() => {
                    if self.batch.pending_rows() > 0 {
                        info!(rows = self.batch.pending_rows(), "flushing on timer");
                        if let Err(error) = self.batch.flush().await {
                            error!(%error, "timer-driven flush failed");
                            return Err(error);
                        }
                    }
                }
                event = self.source.next_event() => {
                    match event {
                        Ok(Some(event)) => {
                            if let Err(error) = self.handle_event(event).await {
                                if error.is_fatal() {
                                    error!(%error, "fatal harvester error");
                                    return Err(error);
                                }
                                warn!(%error, "dropping one capture");
                            }
                        }
                        Ok(None) => {
                            info!("ingest source exhausted; flushing remainder and stopping");
                            self.batch.flush().await?;
                            return Ok(());
                        }
                        Err(error) => {
                            error!(%error, "ingest source failure");
                            return Err(error);
                        }
                    }
                }
            }
        }
    }

    async fn handle_event(&mut self, event: IngestEvent) -> Result<(), VnetError> {
        match event {
            IngestEvent::Begin(metadata) => {
                self.assembler.begin(metadata);
                Ok(())
            }
            IngestEvent::Chunk(chunk) => {
                let Some(assembled) = self.assembler.ingest(chunk)? else {
                    return Ok(());
                };
                let record_bytes = build_response_record(&assembled)?;
                let row = CaptureRow::from_capture(&assembled, record_bytes);
                let should_flush = self.batch.push(row);
                if should_flush {
                    info!(rows = self.batch.pending_rows(), "flushing on threshold");
                    self.batch.flush().await?;
                }
                Ok(())
            }
        }
    }
}
