use crate::server::CaptureServer;
use crate::session::{CaptureState, CompletedFlow};
use crate::sink::CapturedResponse;
use crate::warc::writer::{WarcWriter, WarcWriterConfig};
use anyhow::Result;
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
        let (completed_tx, completed_rx) = mpsc::channel::<CompletedFlow>(4096);
        let state = CaptureState::new(completed_tx);

        let (warc_tx, warc_rx) = mpsc::channel::<CompletedFlow>(4096);
        let (record_tx, record_rx) = mpsc::channel::<CompletedFlow>(4096);

        let writer = WarcWriter::new(WarcWriterConfig {
            output_dir: self.cfg.warc_output_dir.clone(),
            prefix: self.cfg.warc_prefix.clone(),
            max_warc_bytes: self.cfg.max_warc_bytes,
        })?;

        tokio::spawn(async move {
            if let Err(err) = completed_flow_fanout(completed_rx, warc_tx, record_tx).await {
                error!(error=%err, "completed flow fanout failed");
            }
        });

        tokio::spawn(async move {
            if let Err(err) = warc_writer_loop(warc_rx, writer).await {
                error!(error=%err, "warc writer loop failed");
            }
        });

        tokio::spawn(async move {
            if let Err(err) = record_builder_loop(record_rx).await {
                error!(error=%err, "record builder loop failed");
            }
        });

        let server = CaptureServer::new(self.cfg.addr.clone(), state);
        server.run().await
    }
}

async fn completed_flow_fanout(
    mut rx: mpsc::Receiver<CompletedFlow>,
    warc_tx: mpsc::Sender<CompletedFlow>,
    record_tx: mpsc::Sender<CompletedFlow>,
) -> Result<()> {
    while let Some(flow) = rx.recv().await {
        warc_tx.send(flow.clone()).await?;
        record_tx.send(flow).await?;
    }

    Ok(())
}

async fn warc_writer_loop(
    mut rx: mpsc::Receiver<CompletedFlow>,
    mut writer: WarcWriter,
) -> Result<()> {
    while let Some(flow) = rx.recv().await {
        match writer.write_flow(&flow) {
            Ok(receipt) => {
                info!(session=%flow.session_id, flow=%flow.flow_id, object_key=%receipt.object_key, bytes=receipt.bytes_written, "flow persisted to rolling warc");
            }
            Err(err) => {
                error!(session=%flow.session_id, flow=%flow.flow_id, url=%flow.url, error=%err, "warc write failed");
            }
        }
    }

    let _ = writer.close()?;
    Ok(())
}

async fn record_builder_loop(mut rx: mpsc::Receiver<CompletedFlow>) -> Result<()> {
    while let Some(flow) = rx.recv().await {
        let captured = CapturedResponse::from(flow);

        info!(
            capture_id=%captured.capture_id,
            url=%captured.url,
            status=captured.status_code,
            content_type=?captured.content_type,
            bytes=captured.response_body.len(),
            "captured response ready for extraction/sink"
        );
    }

    Ok(())
}
