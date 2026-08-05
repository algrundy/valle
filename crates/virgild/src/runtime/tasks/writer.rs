use anyhow::Result;
use tokio::sync::mpsc;
use tracing::{info, warn};

use crate::runtime::{config::EngineConfig, messages::EngineEvent};

pub async fn run_writer_task(
    config: EngineConfig,
    mut rx: mpsc::Receiver<EngineEvent>,
) -> Result<()> {
    info!(
        clickhouse_url=?config.clickhouse_url,
        database=%config.clickhouse_database,
        "writer task started"
    );

    while let Some(event) = rx.recv().await {
        match event {
            EngineEvent::MentionsExtracted {
                document_id,
                mentions,
            } => {
                // Next patch: real ClickHouse JSONEachRow insert here.
                info!(
                    %document_id,
                    count = mentions.len(),
                    "mentions ready for insert"
                );

                for mention in mentions.iter().take(5) {
                    info!(
                        surface=%mention.surface_text,
                        entity_type=%mention.entity_type,
                        confidence=mention.confidence,
                        "mention preview"
                    );
                }
            }

            EngineEvent::MentionsPersisted { document_id, count } => {
                info!(%document_id, count, "mentions persisted");
            }

            EngineEvent::DocumentFailed { document_id, error } => {
                warn!(%document_id, %error, "document failed");
            }
        }
    }

    Ok(())
}
