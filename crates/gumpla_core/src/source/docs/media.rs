use serde::{Deserialize, Serialize};

use crate::source::docs::fact::EvidenceRef;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MediaFact {
    pub media_id: String,

    pub source_document_id: String,

    pub media_type: MediaType,

    pub url: String,

    pub metadata: Vec<MediaMetadata>,

    pub evidence_ref: EvidenceRef,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum MediaType {
    Pdf,
    Image,
    Audio,
    Video,
    Other,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MediaMetadata {
    pub key: String,
    pub value: String,
}
