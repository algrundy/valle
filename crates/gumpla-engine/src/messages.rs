use gumpla_ner::{ExtractionInput, Mention};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum EngineCommand {
    ExtractDocument(ExtractionInput),
    Shutdown,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum EngineEvent {
    MentionsExtracted {
        document_id: String,
        mentions: Vec<Mention>,
    },

    MentionsPersisted {
        document_id: String,
        count: usize,
    },

    DocumentFailed {
        document_id: String,
        error: String,
    },
}
