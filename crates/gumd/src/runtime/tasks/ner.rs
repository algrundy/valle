use anyhow::Result;
use gum_ner::{OnnxExtractionEngine, OnnxNerConfig};
use tokio::sync::mpsc;
use tracing::{error, info};

use crate::runtime::{
    config::EngineConfig,
    messages::{EngineCommand, EngineEvent},
};

pub async fn run_ner_task(
    config: EngineConfig,
    mut rx: mpsc::Receiver<EngineCommand>,
    writer_tx: mpsc::Sender<EngineEvent>,
) -> Result<()> {
    let ner = OnnxExtractionEngine::new(OnnxNerConfig {
        model_dir: config.ner_model_dir,
        max_length: config.ner_max_length,
        score_threshold: config.ner_score_threshold,
    })?;

    info!("ner task started");

    while let Some(cmd) = rx.recv().await {
        match cmd {
            EngineCommand::ExtractDocument(input) => {
                let document_id = input.document_id.clone();

                match ner.extract(input).await {
                    Ok(rows) => {
                        writer_tx
                            .send(EngineEvent::MentionsExtracted {
                                document_id,
                                mentions: rows.mentions,
                            })
                            .await?;
                    }

                    Err(err) => {
                        error!(%document_id, error=%err, "ner extraction failed");

                        writer_tx
                            .send(EngineEvent::DocumentFailed {
                                document_id,
                                error: err.to_string(),
                            })
                            .await?;
                    }
                }
            }

            EngineCommand::Shutdown => {
                info!("ner task shutting down");
                break;
            }
        }
    }

    Ok(())
}
