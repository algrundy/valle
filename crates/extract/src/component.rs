use std::{collections::BTreeMap, sync::Arc};

use anyhow::{Result, anyhow};
use serde::{Deserialize, Serialize};

use crate::{
    artifact::{ArtifactDescriptor, ArtifactReader},
    document::StructuredDocument,
    pipeline::{ExtractionEventSink, ExtractionReport},
};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ComponentDescriptor {
    pub id: String,
    pub revision: u32,
    pub kind: ComponentKind,
    pub accepts: Vec<String>,
    pub emits: Vec<String>,
    pub capabilities: Vec<String>,
    pub execution_class: ExecutionClass,
    pub maximum_materialized_bytes: u64,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ComponentKind {
    Decoder,
    Analyzer,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ExecutionClass {
    Inline,
    Blocking,
    HeavyWorker,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Support {
    Unsupported,
    ContentSniff,
    ContentType,
    Exact,
}

#[derive(Debug, Clone)]
pub struct ExtractionContext {
    pub execution_id: String,
    pub tenant_scope: Option<String>,
    pub deadline_unix_ms: Option<u64>,
}

pub trait DocumentDecoder: Send + Sync {
    fn descriptor(&self) -> ComponentDescriptor;
    fn supports(&self, artifact: &ArtifactDescriptor) -> Support;
    fn decode(
        &self,
        context: &ExtractionContext,
        artifact: &mut dyn ArtifactReader,
        sink: &mut dyn ExtractionEventSink,
    ) -> Result<ExtractionReport>;
}

pub trait DocumentAnalyzer: Send + Sync {
    fn descriptor(&self) -> ComponentDescriptor;
    fn supports(&self, document: &StructuredDocument) -> Support;
    fn analyze(
        &self,
        context: &ExtractionContext,
        document: &StructuredDocument,
        sink: &mut dyn ExtractionEventSink,
    ) -> Result<ExtractionReport>;
}

#[derive(Default)]
pub struct ComponentRegistry {
    decoders: BTreeMap<String, Arc<dyn DocumentDecoder>>,
    analyzers: BTreeMap<String, Arc<dyn DocumentAnalyzer>>,
}

impl ComponentRegistry {
    pub fn register_decoder(&mut self, decoder: Arc<dyn DocumentDecoder>) -> Result<()> {
        let id = decoder.descriptor().id;
        if self.decoders.insert(id.clone(), decoder).is_some() {
            return Err(anyhow!("duplicate decoder component: {id}"));
        }
        Ok(())
    }

    pub fn register_analyzer(&mut self, analyzer: Arc<dyn DocumentAnalyzer>) -> Result<()> {
        let id = analyzer.descriptor().id;
        if self.analyzers.insert(id.clone(), analyzer).is_some() {
            return Err(anyhow!("duplicate analyzer component: {id}"));
        }
        Ok(())
    }

    pub fn decoder(&self, id: &str) -> Option<Arc<dyn DocumentDecoder>> {
        self.decoders.get(id).cloned()
    }

    pub fn analyzer(&self, id: &str) -> Option<Arc<dyn DocumentAnalyzer>> {
        self.analyzers.get(id).cloned()
    }

    pub fn decoder_descriptors(&self) -> Vec<ComponentDescriptor> {
        self.decoders
            .values()
            .map(|item| item.descriptor())
            .collect()
    }

    pub fn analyzer_descriptors(&self) -> Vec<ComponentDescriptor> {
        self.analyzers
            .values()
            .map(|item| item.descriptor())
            .collect()
    }
}
