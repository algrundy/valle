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
