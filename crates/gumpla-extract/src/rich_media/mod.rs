pub mod audio;
pub mod aux;
pub mod image;
pub mod pdf;

pub mod traits;

pub use aux::{content_type_is, metadata, stable_doc_id};
pub use traits::{
    ExtractedFact, ExtractionSink, MediaInput, MediaMetadata, RichMediaExtractor, SearchDocument,
    VecExtractionSink,
};

pub fn default_extractors() -> Vec<Box<dyn RichMediaExtractor + Send + Sync>> {
    vec![
        Box::new(pdf::PdfExtractor::default()),
        Box::new(image::ImageExtractor::default()),
        Box::new(audio::AudioExtractor::default()),
    ]
}
