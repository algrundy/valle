use anyhow::Result;
use serde::Serialize;

#[derive(Debug, Clone)]
pub struct MediaInput<'a> {
    pub url: Option<&'a str>,
    pub content_type: Option<&'a str>,
    pub bytes: &'a [u8],
    pub source_doc_id: &'a str,
}

#[derive(Debug, Clone, Serialize)]
pub struct SearchDocument {
    pub doc_id: String,
    pub source_doc_id: String,
    pub url: Option<String>,
    pub title: Option<String>,
    pub content_type: Option<String>,
    pub text: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct ExtractedFact {
    pub fact_type: String,
    pub source_doc_id: String,
    pub subject: String,
    pub predicate: String,
    pub object: String,
    pub value: Option<String>,
    pub confidence: f32,
}

#[derive(Debug, Clone, Serialize)]
pub struct MediaMetadata {
    pub source_doc_id: String,
    pub url: Option<String>,
    pub media_type: String,
    pub key: String,
    pub value: String,
}

pub trait ExtractionSink {
    fn document(&mut self, document: SearchDocument) -> Result<()>;
    fn fact(&mut self, fact: ExtractedFact) -> Result<()>;
    fn metadata(&mut self, metadata: MediaMetadata) -> Result<()>;
}

#[derive(Debug, Default)]
pub struct VecExtractionSink {
    pub documents: Vec<SearchDocument>,
    pub facts: Vec<ExtractedFact>,
    pub metadata: Vec<MediaMetadata>,
}

impl VecExtractionSink {
    pub fn new() -> Self {
        Self::default()
    }
}

impl ExtractionSink for VecExtractionSink {
    fn document(&mut self, document: SearchDocument) -> Result<()> {
        self.documents.push(document);
        Ok(())
    }

    fn fact(&mut self, fact: ExtractedFact) -> Result<()> {
        self.facts.push(fact);
        Ok(())
    }

    fn metadata(&mut self, metadata: MediaMetadata) -> Result<()> {
        self.metadata.push(metadata);
        Ok(())
    }
}

pub trait RichMediaExtractor {
    fn name(&self) -> &'static str;
    fn supports(&self, content_type: Option<&str>, bytes: &[u8]) -> bool;
    fn extract(&self, input: MediaInput<'_>, sink: &mut dyn ExtractionSink) -> Result<()>;
}

// pub fn stable_doc_id(prefix: &str, source_doc_id: &str, suffix: &str) -> String {
//     use sha2::{Digest, Sha256};

//     let mut hasher = Sha256::new();
//     hasher.update(prefix.as_bytes());
//     hasher.update(b":");
//     hasher.update(source_doc_id.as_bytes());
//     hasher.update(b":");
//     hasher.update(suffix.as_bytes());

//     format!("{}_{}", prefix, hex::encode(hasher.finalize()))
// }

// pub fn content_type_is(content_type: Option<&str>, expected_prefix: &str) -> bool {
//     content_type
//         .map(|ct| ct.to_ascii_lowercase().starts_with(expected_prefix))
//         .unwrap_or(false)
// }

// pub fn metadata(
//     input: &MediaInput<'_>,
//     media_type: impl Into<String>,
//     key: impl Into<String>,
//     value: impl Into<String>,
// ) -> MediaMetadata {
//     MediaMetadata {
//         source_doc_id: input.source_doc_id.to_string(),
//         url: input.url.map(ToOwned::to_owned),
//         media_type: media_type.into(),
//         key: key.into(),
//         value: value.into(),
//     }
// }
