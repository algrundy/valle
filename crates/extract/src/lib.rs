pub mod artifact;
pub mod candidate;
pub mod component;
pub mod decoders;
pub mod document;
pub mod legacy;
pub mod pipeline;
pub mod plan;
pub mod rich_media;
pub mod task;
pub mod tenancy;
pub mod web;

pub use task::{
    ExtractCommand, ExtractConfig, ExtractInput, ExtractOutput, ExtractTaskEvent, extract_once,
    run_extract_task,
};

pub use artifact::{ArtifactDescriptor, ArtifactReader, InMemoryArtifact};
pub use candidate::{ExtractionCandidate, ExtractionMethod};
pub use component::{
    ComponentDescriptor, ComponentKind, ComponentRegistry, DocumentAnalyzer, DocumentDecoder,
    ExecutionClass, ExtractionContext, Support,
};
pub use document::{
    BlockKind, BoundingBox, DocumentBlock, EvidenceLocator, ExtractedTable, StructuredDocument,
    TableCell,
};
pub use legacy::{LegacyDecoderAdapter, default_component_registry};
pub use pipeline::{
    ExtractionCheckpoint, ExtractionEvent, ExtractionEventSink, ExtractionProgress,
    ExtractionReport, ExtractionWarning, VecEventSink,
};
pub use plan::{ComponentRef, ExtractionPlan, execute_decoder};
