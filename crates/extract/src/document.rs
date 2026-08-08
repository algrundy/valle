use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct StructuredDocument {
    pub document_id: String,
    pub artifact_id: String,
    pub source_doc_id: String,
    pub document_type: Option<String>,
    pub title: Option<String>,
    pub language: Option<String>,
    pub metadata: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum BlockKind {
    Heading,
    Paragraph,
    Table,
    Image,
    Metadata,
    Unknown,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DocumentBlock {
    pub block_id: String,
    pub document_id: String,
    pub kind: BlockKind,
    pub text: Option<String>,
    pub evidence: EvidenceLocator,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ExtractedTable {
    pub table_id: String,
    pub document_id: String,
    pub rows: Vec<Vec<TableCell>>,
    pub evidence: EvidenceLocator,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct TableCell {
    pub row: u32,
    pub column: u32,
    pub text: String,
    pub evidence: EvidenceLocator,
}

/// A locator points back to the immutable artifact. Optional coordinates allow
/// each decoder to preserve the strongest provenance its medium supports.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct EvidenceLocator {
    pub artifact_id: String,
    pub document_id: Option<String>,
    pub page: Option<u32>,
    pub byte_start: Option<u64>,
    pub byte_end: Option<u64>,
    pub char_start: Option<u64>,
    pub char_end: Option<u64>,
    pub dom_path: Option<String>,
    pub bounding_box: Option<BoundingBox>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub struct BoundingBox {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}
