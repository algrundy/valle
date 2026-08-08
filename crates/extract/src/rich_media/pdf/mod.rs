use anyhow::Result;

use crate::rich_media::{
    content_type_is, metadata, stable_doc_id,
    traits::{ExtractionSink, MediaInput, RichMediaExtractor, SearchDocument},
};

/// Backwards-compatible name for the default PDF text extractor.
pub type PdfExtractor = PdfTextExtractor;

/// Cheap/default PDF metadata extractor.
///
/// This should be safe to run in the normal extraction path. It does not try to
/// OCR or do any heavyweight page rendering. It only emits basic facts that are
/// useful for routing/scheduling later systems.
#[derive(Debug, Default)]
pub struct PdfMetaExtractor;

impl RichMediaExtractor for PdfMetaExtractor {
    fn name(&self) -> &'static str {
        "pdf_meta_v1"
    }

    fn supports(&self, content_type: Option<&str>, bytes: &[u8]) -> bool {
        is_pdf(content_type, bytes)
    }

    fn extract(&self, input: MediaInput<'_>, sink: &mut dyn ExtractionSink) -> Result<()> {
        sink.metadata(metadata(
            &input,
            "pdf",
            "byte_length",
            input.bytes.len().to_string(),
        ))?;

        sink.metadata(metadata(&input, "pdf", "magic", pdf_magic(input.bytes)))?;

        if let Some(version) = pdf_version(input.bytes) {
            sink.metadata(metadata(&input, "pdf", "version", version))?;
        }

        // This is intentionally just a scheduling hint. The heavier OCR extractor
        // should be selected by the pipeline/scheduler, not hidden inside the
        // cheap metadata extractor.
        sink.metadata(metadata(&input, "pdf", "ocr_candidate", "true"))?;

        Ok(())
    }
}

/// Default V1 PDF text extractor.
///
/// This extracts embedded text only. It should be part of the normal Gumpla V1
/// path because PDFs are high-value textual artifacts. Scanned/image-only PDFs
/// will usually produce empty text here; those can be routed to PdfOcrExtractor
/// by the scheduler later.
#[derive(Debug, Default)]
pub struct PdfTextExtractor;

impl RichMediaExtractor for PdfTextExtractor {
    fn name(&self) -> &'static str {
        "pdf_text_v1"
    }

    fn supports(&self, content_type: Option<&str>, bytes: &[u8]) -> bool {
        is_pdf(content_type, bytes)
    }

    fn extract(&self, input: MediaInput<'_>, sink: &mut dyn ExtractionSink) -> Result<()> {
        // Keep the cheap PDF metadata available even when only the text extractor
        // is registered.
        PdfMetaExtractor.extract(input.clone(), sink)?;

        let text = pdf_extract::extract_text_from_mem(input.bytes)?;
        let cleaned = normalize_text(&text);

        if cleaned.is_empty() {
            sink.metadata(metadata(&input, "pdf", "embedded_text", "false"))?;
            sink.metadata(metadata(&input, "pdf", "ocr_recommended", "true"))?;
            return Ok(());
        }

        sink.metadata(metadata(&input, "pdf", "embedded_text", "true"))?;
        sink.metadata(metadata(
            &input,
            "pdf",
            "text_length",
            cleaned.len().to_string(),
        ))?;

        sink.document(SearchDocument {
            doc_id: stable_doc_id("pdf", input.source_doc_id, "text"),
            source_doc_id: input.source_doc_id.to_string(),
            url: input.url.map(ToOwned::to_owned),
            title: None,
            content_type: input.content_type.map(ToOwned::to_owned),
            text: cleaned,
        })?;

        Ok(())
    }
}

/// Heavy PDF OCR extractor placeholder.
///
/// This is intentionally a separate extractor from PdfTextExtractor. The normal
/// pipeline can run `pdf_text_v1` cheaply, then enqueue `pdf_ocr_v1` only for
/// PDFs with no embedded text or when the user explicitly enables OCR.
///
/// Actual OCR usually requires rasterizing PDF pages first, then running an OCR
/// engine over the rendered page images. That should happen in a heavyweight
/// worker/scheduler path, not hidden in default extraction.
#[derive(Debug, Clone)]
pub struct PdfOcrExtractor {
    pub max_pages: Option<usize>,
}

impl Default for PdfOcrExtractor {
    fn default() -> Self {
        Self {
            max_pages: Some(10),
        }
    }
}

impl RichMediaExtractor for PdfOcrExtractor {
    fn name(&self) -> &'static str {
        "pdf_ocr_v1"
    }

    fn supports(&self, content_type: Option<&str>, bytes: &[u8]) -> bool {
        is_pdf(content_type, bytes)
    }

    fn extract(&self, input: MediaInput<'_>, sink: &mut dyn ExtractionSink) -> Result<()> {
        sink.metadata(metadata(&input, "pdf", "ocr_requested", "true"))?;

        if let Some(max_pages) = self.max_pages {
            sink.metadata(metadata(
                &input,
                "pdf",
                "ocr_max_pages",
                max_pages.to_string(),
            ))?;
        }

        // For now this extractor marks the work as explicitly schedulable. The
        // heavy scheduler can pick this up and route to a renderer/OCR backend.
        // Keeping this separate prevents default extraction from accidentally
        // becoming slow or dependency-heavy.
        sink.metadata(metadata(&input, "pdf", "ocr_status", "scheduled"))?;

        Ok(())
    }
}

fn is_pdf(content_type: Option<&str>, bytes: &[u8]) -> bool {
    content_type_is(content_type, "application/pdf") || bytes.starts_with(b"%PDF-")
}

fn normalize_text(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn pdf_magic(bytes: &[u8]) -> String {
    if bytes.starts_with(b"%PDF-") {
        "true".to_string()
    } else {
        "false".to_string()
    }
}

fn pdf_version(bytes: &[u8]) -> Option<String> {
    let header = bytes.get(..16)?;
    let text = std::str::from_utf8(header).ok()?;
    let version = text
        .strip_prefix("%PDF-")?
        .chars()
        .take(3)
        .collect::<String>();

    if version.is_empty() {
        None
    } else {
        Some(version)
    }
}
