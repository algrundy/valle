use anyhow::{Result, anyhow};
use serde::{Deserialize, Serialize};
use tokio::sync::mpsc;
use tracing::{error, info};

use crate::{
    rich_media::{
        MediaInput, MediaMetadata, SearchDocument, VecExtractionSink, default_extractors,
        stable_doc_id,
    },
    web::{
        html,
        resources::{ExtractedResource, ResourceExtractionOptions, extract_resources},
    },
};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExtractConfig {
    pub max_html_resources: usize,
    pub include_cross_origin_resources: bool,
    pub include_iframes: bool,
}

impl Default for ExtractConfig {
    fn default() -> Self {
        Self {
            max_html_resources: 50,
            include_cross_origin_resources: true,
            include_iframes: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum ExtractCommand {
    Extract(ExtractInput),
    Shutdown,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExtractInput {
    pub source_doc_id: String,
    pub url: Option<String>,
    pub content_type: Option<String>,
    pub bytes: Vec<u8>,
}

#[derive(Debug, Clone, Serialize)]
pub enum ExtractTaskEvent {
    Extracted(ExtractOutput),
    Failed {
        source_doc_id: String,
        error: String,
    },
}

#[derive(Debug, Clone, Serialize)]
pub struct ExtractOutput {
    pub source_doc_id: String,
    pub url: Option<String>,
    pub content_type: Option<String>,
    pub documents: Vec<SearchDocument>,
    pub facts: Vec<crate::rich_media::ExtractedFact>,
    pub metadata: Vec<MediaMetadata>,
    pub resources: Vec<ExtractedResource>,
}

pub async fn run_extract_task(
    config: ExtractConfig,
    mut rx: mpsc::Receiver<ExtractCommand>,
    tx: mpsc::Sender<ExtractTaskEvent>,
) -> Result<()> {
    info!("extract task started");

    while let Some(command) = rx.recv().await {
        match command {
            ExtractCommand::Extract(input) => {
                let source_doc_id = input.source_doc_id.clone();

                match extract_once(&config, input) {
                    Ok(output) => {
                        tx.send(ExtractTaskEvent::Extracted(output)).await?;
                    }
                    Err(err) => {
                        error!(%source_doc_id, error = %err, "extract failed");
                        tx.send(ExtractTaskEvent::Failed {
                            source_doc_id,
                            error: err.to_string(),
                        })
                        .await?;
                    }
                }
            }
            ExtractCommand::Shutdown => {
                info!("extract task shutting down");
                break;
            }
        }
    }

    Ok(())
}

pub fn extract_once(config: &ExtractConfig, input: ExtractInput) -> Result<ExtractOutput> {
    let mut sink = VecExtractionSink::new();
    let mut resources = Vec::new();

    if is_html(input.content_type.as_deref(), &input.bytes) {
        let text = std::str::from_utf8(&input.bytes)
            .map_err(|err| anyhow!("html input is not valid utf-8: {err}"))?;

        let visible_text = html::extract_visibleish_text(text);
        let title = html::extract_title(text);

        if !visible_text.is_empty() {
            sink.documents.push(SearchDocument {
                doc_id: stable_doc_id("html", &input.source_doc_id, "visible_text"),
                source_doc_id: input.source_doc_id.clone(),
                url: input.url.clone(),
                title,
                content_type: input.content_type.clone(),
                text: visible_text,
            });
        }

        if let Some(url) = input.url.as_deref() {
            resources = extract_resources(
                url,
                text,
                ResourceExtractionOptions {
                    max_resources: config.max_html_resources,
                    include_cross_origin: config.include_cross_origin_resources,
                    include_iframes: config.include_iframes,
                },
            )?;
        }
    } else {
        let media_input = MediaInput {
            url: input.url.as_deref(),
            content_type: input.content_type.as_deref(),
            bytes: &input.bytes,
            source_doc_id: &input.source_doc_id,
        };

        let mut handled = false;

        for extractor in default_extractors() {
            if extractor.supports(input.content_type.as_deref(), &input.bytes) {
                extractor.extract(media_input.clone(), &mut sink)?;
                handled = true;
            }
        }

        if !handled {
            sink.metadata.push(MediaMetadata {
                source_doc_id: input.source_doc_id.clone(),
                url: input.url.clone(),
                media_type: "unknown".to_string(),
                key: "byte_length".to_string(),
                value: input.bytes.len().to_string(),
            });
        }
    }

    Ok(ExtractOutput {
        source_doc_id: input.source_doc_id,
        url: input.url,
        content_type: input.content_type,
        documents: sink.documents,
        facts: sink.facts,
        metadata: sink.metadata,
        resources,
    })
}

fn is_html(content_type: Option<&str>, bytes: &[u8]) -> bool {
    if content_type
        .map(|ct| ct.to_ascii_lowercase().contains("html"))
        .unwrap_or(false)
    {
        return true;
    }

    let sniff = bytes
        .get(..bytes.len().min(512))
        .and_then(|b| std::str::from_utf8(b).ok())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();

    sniff.contains("<!doctype html") || sniff.contains("<html")
}
