use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResourceRef {
    pub resource_id: String,

    pub source_document_id: String,

    pub url: String,
    pub normalized_url: String,

    pub resource_type: ResourceType,
    pub relationship_type: RelationshipType,

    pub priority: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum ResourceType {
    Stylesheet,
    Script,
    Image,
    Font,
    Media,
    Iframe,
    Other,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum RelationshipType {
    Stylesheet,
    Script,
    Image,
    SrcsetImage,
    Preload,
    Icon,
    Media,
    Iframe,
    Other,
}
