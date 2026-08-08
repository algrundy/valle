use anyhow::Result;
use serde::{Deserialize, Serialize};

use crate::{
    candidate::ExtractionCandidate,
    document::{DocumentBlock, ExtractedTable, StructuredDocument},
    rich_media::MediaMetadata,
};

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum ExtractionEvent {
    DocumentStarted { document: StructuredDocument },
    Block { block: DocumentBlock },
    Table { table: ExtractedTable },
    Candidate { candidate: ExtractionCandidate },
    Metadata { metadata: MediaMetadata },
    Warning { warning: ExtractionWarning },
    Progress { progress: ExtractionProgress },
    Checkpoint { checkpoint: ExtractionCheckpoint },
    DocumentCompleted { document_id: String },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExtractionWarning {
    pub component_id: String,
    pub code: String,
    pub message: String,
    pub recoverable: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExtractionProgress {
    pub component_id: String,
    pub completed: u64,
    pub total: Option<u64>,
    pub unit: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExtractionCheckpoint {
    pub component_id: String,
    pub opaque_cursor: String,
}

pub trait ExtractionEventSink {
    fn emit(&mut self, event: ExtractionEvent) -> Result<()>;
}

#[derive(Debug, Default)]
pub struct VecEventSink {
    pub events: Vec<ExtractionEvent>,
}

impl ExtractionEventSink for VecEventSink {
    fn emit(&mut self, event: ExtractionEvent) -> Result<()> {
        self.events.push(event);
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExtractionReport {
    pub component_id: String,
    pub component_revision: u32,
    pub emitted_events: u64,
    pub warnings: u64,
    pub complete: bool,
}
