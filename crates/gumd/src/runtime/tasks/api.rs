use anyhow::Result;
use chrono::Utc;
use gum_ner::{ExtractionInput, TextSegment};
use tokio::sync::mpsc;
use tracing::info;

use crate::runtime::{config::EngineConfig, messages::EngineCommand};

pub async fn run_api_task(
    config: EngineConfig,
    extract_tx: mpsc::Sender<EngineCommand>,
) -> Result<()> {
    info!(addr=%config.api_addr, "debug api task started");

    // Temporary smoke test.
    // Replace this with axum once the internal pipeline is proven.
    let input = ExtractionInput {
        artifact_id: "artifact:test".to_string(),
        document_id: "document:test".to_string(),
        source_id: Some("engine-smoke-test".to_string()),
        observed_at: Utc::now(),
        segments: vec![TextSegment {
            segment_id: "segment:0".to_string(),
            text: "John Smith criticized Acme Corporation in Minnesota.".to_string(),
            evidence_ref: "debug:0".to_string(),
            properties_json: serde_json::json!({}),
        }],
    };

    extract_tx
        .send(EngineCommand::ExtractDocument(input))
        .await?;

    info!("debug extraction message sent");

    std::future::pending::<()>().await;
    Ok(())
}
