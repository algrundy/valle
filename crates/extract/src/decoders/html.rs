use std::collections::BTreeMap;

use anyhow::{Result, anyhow};

use crate::{
    artifact::{ArtifactDescriptor, ArtifactReader},
    component::{
        ComponentDescriptor, ComponentKind, DocumentDecoder, ExecutionClass, ExtractionContext,
        Support,
    },
    document::{BlockKind, DocumentBlock, EvidenceLocator, StructuredDocument},
    pipeline::{ExtractionEvent, ExtractionEventSink, ExtractionReport},
    rich_media::stable_doc_id,
    web::html::{extract_title, extract_visibleish_text},
};

#[derive(Debug, Clone)]
pub struct HtmlDecoder {
    pub maximum_materialized_bytes: u64,
}

impl Default for HtmlDecoder {
    fn default() -> Self {
        Self {
            maximum_materialized_bytes: 128 * 1024 * 1024,
        }
    }
}

impl DocumentDecoder for HtmlDecoder {
    fn descriptor(&self) -> ComponentDescriptor {
        ComponentDescriptor {
            id: "document.html.visible_text".into(),
            revision: 1,
            kind: ComponentKind::Decoder,
            accepts: vec!["text/html".into(), "application/xhtml+xml".into()],
            emits: vec!["document.text_block".into()],
            capabilities: vec![],
            execution_class: ExecutionClass::Blocking,
            maximum_materialized_bytes: self.maximum_materialized_bytes,
        }
    }

    fn supports(&self, artifact: &ArtifactDescriptor) -> Support {
        match artifact.content_type.as_deref() {
            Some(content_type)
                if content_type.starts_with("text/html")
                    || content_type.starts_with("application/xhtml+xml") =>
            {
                Support::ContentType
            }
            None => Support::ContentSniff,
            _ => Support::Unsupported,
        }
    }

    fn decode(
        &self,
        _context: &ExtractionContext,
        artifact: &mut dyn ArtifactReader,
        sink: &mut dyn ExtractionEventSink,
    ) -> Result<ExtractionReport> {
        let descriptor = artifact.descriptor().clone();
        let bytes = artifact.materialize(self.maximum_materialized_bytes)?;
        let source = std::str::from_utf8(&bytes)
            .map_err(|error| anyhow!("HTML artifact is not valid UTF-8: {error}"))?;
        let document_id = stable_doc_id("html", &descriptor.source_doc_id, "structured");
        let document = StructuredDocument {
            document_id: document_id.clone(),
            artifact_id: descriptor.artifact_id.clone(),
            source_doc_id: descriptor.source_doc_id,
            document_type: Some("html".into()),
            title: extract_title(source),
            language: None,
            metadata: BTreeMap::new(),
        };
        let locator = EvidenceLocator {
            artifact_id: descriptor.artifact_id,
            document_id: Some(document_id.clone()),
            byte_start: Some(0),
            byte_end: Some(descriptor.size_bytes),
            dom_path: Some("html > body".into()),
            ..EvidenceLocator::default()
        };

        sink.emit(ExtractionEvent::DocumentStarted {
            document: document.clone(),
        })?;
        sink.emit(ExtractionEvent::Block {
            block: DocumentBlock {
                block_id: format!("{document_id}:body"),
                document_id: document_id.clone(),
                kind: BlockKind::Paragraph,
                text: Some(extract_visibleish_text(source)),
                evidence: locator,
            },
        })?;
        sink.emit(ExtractionEvent::DocumentCompleted { document_id })?;

        Ok(ExtractionReport {
            component_id: self.descriptor().id,
            component_revision: 1,
            emitted_events: 3,
            warnings: 0,
            complete: true,
        })
    }
}
