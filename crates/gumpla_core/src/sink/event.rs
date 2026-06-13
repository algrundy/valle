use crate::source::docs::{
    fact::Fact, media::MediaFact, resource::ResourceRef, search::SearchDocument,
};

pub enum SinkEvent {
    Document(SearchDocument),
    Fact(Fact),
    Resource(ResourceRef),
    Media(MediaFact),
}
