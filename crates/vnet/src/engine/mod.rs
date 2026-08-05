use std::time::Duration;

use crate::server::{ArtifactServer, CaptureServer};
use crate::service::artifact::{ArtifactIngestConfig, ArtifactIngestService};
use crate::session::{CaptureState, CompletedFlow};

use crate::uploader::ObjectStorageUploader;
use crate::warc::writer::{WarcWriter, WarcWriterConfig};
use anyhow::Result;
use aws_config::BehaviorVersion;

use tokio::sync::mpsc;
use tracing::{error, info, warn};

#[derive(Debug, Clone)]
pub struct EngineConfig {
    pub capture_addr: String,
    pub artifact_addr: String,

    pub warc_work_dir: String,
    pub warc_bucket: String,
    pub warc_prefix: String,
    pub max_warc_bytes: u64,

    pub artifact_work_dir: String,
    pub artifact_bucket: String,
    pub artifact_prefix: String,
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

        let warc_uploader =
            ObjectStorageUploader::new(client.clone(), self.cfg.warc_bucket.clone());
        let artifact_uploader =
            ObjectStorageUploader::new(client, self.cfg.artifact_bucket.clone());

        let (warc_tx, warc_rx) = mpsc::channel::<CompletedFlow>(4096);
        let state = CaptureState::new(warc_tx);

        let idle_roll_after = Duration::new(1800, 0);

        let writer_config = WarcWriterConfig {
            work_dir: self.cfg.warc_work_dir.clone().into(),
            prefix: self.cfg.warc_prefix.clone(),
            max_warc_bytes: self.cfg.max_warc_bytes,
            bucket: self.cfg.warc_bucket.clone(),
            idle_roll_after,
        };

        let mut writer = WarcWriter::new(writer_config, warc_uploader)?;
        writer.recover_orphaned_warcs().await?;

        tokio::spawn(async move {
            if let Err(err) = warc_writer_loop(warc_rx, writer).await {
                error!(error=%err, "warc writer loop failed");
            }
        });

        let artifact_cfg = ArtifactIngestConfig {
            work_dir: self.cfg.artifact_work_dir.clone().into(),
            bucket: self.cfg.artifact_bucket.clone(),
            prefix: self.cfg.artifact_prefix.clone(),
        };
        let artifact_service = ArtifactIngestService::new(artifact_cfg, artifact_uploader)?;
        let recovered = artifact_service.recover_orphaned_artifacts().await?;
        if !recovered.is_empty() {
            warn!(
                count = recovered.len(),
                "recovered orphaned artifacts on startup"
            );
        }

        let capture_server = CaptureServer::new(self.cfg.capture_addr.clone(), state);
        let artifact_server = ArtifactServer::new(self.cfg.artifact_addr.clone(), artifact_service);

        tokio::try_join!(capture_server.run(), artifact_server.run())?;
        Ok(())
    }
}

async fn warc_writer_loop(
    mut rx: mpsc::Receiver<CompletedFlow>,
    mut writer: WarcWriter,
) -> Result<()> {
    let mut idle_tick = tokio::time::interval(Duration::from_secs(30));

    loop {
        tokio::select! {
            maybe_flow = rx.recv() => {
                let Some(flow) = maybe_flow else {
                    writer.close().await?;
                    return Ok(());
                };

                match writer.write_flow(&flow).await {
                    Ok(receipt) => {
                        info!(session=%flow.session_id, flow=%flow.flow_id, object_key=%receipt.object_key, bytes=receipt.bytes_written, "flow persisted to rolling warc");
                    }
                    Err(err) => {
                        error!(session=%flow.session_id, flow=%flow.flow_id, url=%flow.url, error=%err, "warc write failed");
                    }
                }
            }
            _ = idle_tick.tick() => {
                if let Err(err) = writer.roll_if_idle().await {
                    error!(error=%err, "idle warc roll failed");
                }
            }
        }
    }
}
