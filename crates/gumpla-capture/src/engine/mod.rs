use std::time::Duration;

use crate::server::CaptureServer;
use crate::session::{CaptureState, CompletedFlow};
use crate::sink::CapturedResponse;
use crate::uploader::{self, ObjectStorageUploader};
use crate::warc::writer::{WarcWriter, WarcWriterConfig};
use anyhow::{Result, bail};
use aws_config::BehaviorVersion;

use tokio::sync::mpsc;
use tracing::{error, info};

#[derive(Debug, Clone)]
pub struct EngineConfig {
    pub addr: String,
    pub warc_output_dir: String,
    pub warc_prefix: String,
    pub max_warc_bytes: u64,
}

pub struct CaptureEngine {
    cfg: EngineConfig,
}

impl CaptureEngine {
    pub fn new(cfg: EngineConfig) -> Self {
        Self { cfg }
    }

    pub async fn run(self) -> Result<()> {
        let config = aws_config::load_defaults(BehaviorVersion::latest()).await;
        let client = aws_sdk_s3::Client::new(&config);
        let bucket = "gumwarcs".to_string();
        let uploader = ObjectStorageUploader::new(client, bucket.clone());

        let (warc_tx, warc_rx) = mpsc::channel::<CompletedFlow>(4096);

        let state = CaptureState::new(warc_tx);

        let idle_roll_after = Duration::new(1800, 0);

        let writer_config = WarcWriterConfig {
            work_dir: self.cfg.warc_output_dir.into(),
            prefix: self.cfg.warc_prefix.clone(),
            max_warc_bytes: self.cfg.max_warc_bytes,
            bucket,
            idle_roll_after,
        };

        let writer = WarcWriter::new(writer_config, uploader)?;

        tokio::spawn(async move {
            if let Err(err) = warc_writer_loop(warc_rx, writer).await {
                error!(error=%err, "warc writer loop failed");
            }
        });

        let server = CaptureServer::new(self.cfg.addr.clone(), state);
        server.run().await
    }
}

async fn warc_writer_loop(
    mut rx: mpsc::Receiver<CompletedFlow>,
    mut writer: WarcWriter,
) -> Result<()> {
    while let Some(flow) = rx.recv().await {
        match writer.write_flow(&flow).await {
            Ok(receipt) => {
                info!(session=%flow.session_id, flow=%flow.flow_id, object_key=%receipt.object_key, bytes=receipt.bytes_written, "flow persisted to rolling warc");
            }
            Err(err) => {
                error!(session=%flow.session_id, flow=%flow.flow_id, url=%flow.url, error=%err, "warc write failed");
            }
        }
    }

    Ok(())
}
