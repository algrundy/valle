use std::{collections::BTreeMap, sync::Arc};

use anyhow::{Result, bail};
use serde_json::Value;

use crate::{
    artifact::{ArtifactDescriptor, ArtifactReader},
    candidate::{ExtractionCandidate, ExtractionMethod},
    component::{
        ComponentDescriptor, ComponentKind, ComponentRegistry, DocumentDecoder, ExecutionClass,
        ExtractionContext, Support,
    },
    document::{BlockKind, DocumentBlock, EvidenceLocator, StructuredDocument},
    pipeline::{ExtractionEvent, ExtractionEventSink, ExtractionReport},
    rich_media::{
        ExtractedFact, ExtractionSink, MediaInput, MediaMetadata, RichMediaExtractor,
        SearchDocument, default_extractors,
    },
};

/// Runs an existing `RichMediaExtractor` behind the new decoder contract.
pub struct LegacyDecoderAdapter {
    extractor: Box<dyn RichMediaExtractor + Send + Sync>,
    descriptor: ComponentDescriptor,
}

impl LegacyDecoderAdapter {
    pub fn new(
        extractor: Box<dyn RichMediaExtractor + Send + Sync>,
        accepts: Vec<String>,
        execution_class: ExecutionClass,
        maximum_materialized_bytes: u64,
    ) -> Self {
        let id = format!("legacy.{}", extractor.name());
        Self {
            extractor,
            descriptor: ComponentDescriptor {
                id,
                revision: 1,
                kind: ComponentKind::Decoder,
                accepts,
                emits: vec![
                    "document.text_block".into(),
                    "candidate.legacy_fact".into(),
                    "metadata.media".into(),
                ],
                capabilities: vec![],
                execution_class,
                maximum_materialized_bytes,
            },
        }
    }
}

impl DocumentDecoder for LegacyDecoderAdapter {
    fn descriptor(&self) -> ComponentDescriptor {
        self.descriptor.clone()
    }

    fn supports(&self, artifact: &ArtifactDescriptor) -> Support {
        let Some(content_type) = artifact.content_type.as_deref() else {
            return Support::ContentSniff;
        };

        if self
            .descriptor
            .accepts
            .iter()
            .any(|accepted| content_type.starts_with(accepted))
        {
            Support::ContentType
        } else {
            Support::Unsupported
        }
    }

    fn decode(
        &self,
        _context: &ExtractionContext,
        artifact: &mut dyn ArtifactReader,
        sink: &mut dyn ExtractionEventSink,
    ) -> Result<ExtractionReport> {
        let descriptor = artifact.descriptor().clone();
        let bytes = artifact.materialize(self.descriptor.maximum_materialized_bytes)?;

        if !self
            .extractor
            .supports(descriptor.content_type.as_deref(), &bytes)
        {
            bail!(
                "component {} does not support artifact {}",
                self.descriptor.id,
                descriptor.artifact_id
            );
        }

        let input = MediaInput {
            url: descriptor.source_url.as_deref(),
            content_type: descriptor.content_type.as_deref(),
            bytes: &bytes,
            source_doc_id: &descriptor.source_doc_id,
        };
        let mut bridge = LegacySinkBridge::new(&descriptor, &self.descriptor, sink);
        self.extractor.extract(input, &mut bridge)?;

        Ok(ExtractionReport {
            component_id: self.descriptor.id.clone(),
            component_revision: self.descriptor.revision,
            emitted_events: bridge.emitted,
            warnings: 0,
            complete: true,
        })
    }
}

struct LegacySinkBridge<'a> {
    artifact: &'a ArtifactDescriptor,
    component: &'a ComponentDescriptor,
    sink: &'a mut dyn ExtractionEventSink,
    emitted: u64,
}

impl<'a> LegacySinkBridge<'a> {
    fn new(
        artifact: &'a ArtifactDescriptor,
        component: &'a ComponentDescriptor,
        sink: &'a mut dyn ExtractionEventSink,
    ) -> Self {
        Self {
            artifact,
            component,
            sink,
            emitted: 0,
        }
    }

    fn emit(&mut self, event: ExtractionEvent) -> Result<()> {
        self.sink.emit(event)?;
        self.emitted += 1;
        Ok(())
    }

    fn locator(&self, document_id: Option<String>) -> EvidenceLocator {
        EvidenceLocator {
            artifact_id: self.artifact.artifact_id.clone(),
            document_id,
            byte_start: Some(0),
            byte_end: Some(self.artifact.size_bytes),
            ..EvidenceLocator::default()
        }
    }
}

impl ExtractionSink for LegacySinkBridge<'_> {
    fn document(&mut self, document: SearchDocument) -> Result<()> {
        let structured = StructuredDocument {
            document_id: document.doc_id.clone(),
            artifact_id: self.artifact.artifact_id.clone(),
            source_doc_id: document.source_doc_id,
            document_type: document.content_type,
            title: document.title,
            language: None,
            metadata: BTreeMap::new(),
        };
        self.emit(ExtractionEvent::DocumentStarted {
            document: structured.clone(),
        })?;
        self.emit(ExtractionEvent::Block {
            block: DocumentBlock {
                block_id: format!("{}:legacy-text", structured.document_id),
                document_id: structured.document_id.clone(),
                kind: BlockKind::Paragraph,
                text: Some(document.text),
                evidence: self.locator(Some(structured.document_id.clone())),
            },
        })?;
        self.emit(ExtractionEvent::DocumentCompleted {
            document_id: structured.document_id,
        })
    }

    fn fact(&mut self, fact: ExtractedFact) -> Result<()> {
        let mut fields = BTreeMap::new();
        fields.insert("fact_type".into(), Value::String(fact.fact_type));
        fields.insert("subject".into(), Value::String(fact.subject));
        fields.insert("predicate".into(), Value::String(fact.predicate));
        fields.insert("object".into(), Value::String(fact.object));
        if let Some(value) = fact.value {
            fields.insert("value".into(), Value::String(value));
        }

        self.emit(ExtractionEvent::Candidate {
            candidate: ExtractionCandidate {
                candidate_id: crate::rich_media::stable_doc_id(
                    "candidate",
                    &fact.source_doc_id,
                    &format!("{}:{}", self.component.id, self.emitted),
                ),
                candidate_type: "legacy_fact".into(),
                fields,
                evidence: vec![self.locator(None)],
                method: ExtractionMethod {
                    component_id: self.component.id.clone(),
                    component_revision: self.component.revision,
                    model_revision: None,
                },
                confidence: fact.confidence,
                warnings: vec!["legacy extractor output requires canonical fact validation".into()],
            },
        })
    }

    fn metadata(&mut self, metadata: MediaMetadata) -> Result<()> {
        self.emit(ExtractionEvent::Metadata { metadata })
    }
}

pub fn default_component_registry() -> Result<ComponentRegistry> {
    let mut registry = ComponentRegistry::default();

    registry.register_decoder(Arc::new(crate::decoders::html::HtmlDecoder::default()))?;

    for extractor in default_extractors() {
        let (accepts, class, limit) = match extractor.name() {
            "pdf_text_v1" => (
                vec!["application/pdf".into()],
                ExecutionClass::Blocking,
                512 * 1024 * 1024,
            ),
            "image_extractor_v1" => (
                vec!["image/".into()],
                ExecutionClass::Blocking,
                128 * 1024 * 1024,
            ),
            "audio_extractor_v1" => (
                vec!["audio/".into()],
                ExecutionClass::Blocking,
                512 * 1024 * 1024,
            ),
            _ => (vec![], ExecutionClass::Blocking, 64 * 1024 * 1024),
        };

        registry.register_decoder(Arc::new(LegacyDecoderAdapter::new(
            extractor, accepts, class, limit,
        )))?;
    }

    Ok(registry)
}
