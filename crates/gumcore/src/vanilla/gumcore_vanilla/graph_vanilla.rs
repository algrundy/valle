use serde::Serialize;

#[derive(Debug, Serialize)]
pub struct GraphChunk {
    pub trace_id: String,
    pub seq: u64,
    pub done: bool,
    pub nodes: Vec<GraphNode>,
    pub edges: Vec<GraphEdge>,
}

#[derive(Debug, Serialize, Clone)]
pub struct GraphNode {
    pub id: String,
    pub labels: Vec<String>,
    pub kind: Option<String>,
    pub title: Option<String>,
    pub properties: serde_json::Value,
}

#[derive(Debug, Serialize, Clone)]
pub struct GraphEdge {
    pub id: String,
    pub source: String,
    pub target: String,
    pub kind: String,
    pub label: String,
    pub properties: serde_json::Value,
}

#[derive(Debug, serde::Serialize, Clone)]
pub struct ProjectionEdge {
    pub source_id: String,
    pub source_label: String,
    pub source_kind: String,
    pub source_lat: f64,
    pub source_lon: f64,

    pub target_id: String,
    pub target_label: String,
    pub target_kind: String,
    pub target_lat: f64,
    pub target_lon: f64,

    pub edge_kind: String,
    pub weight: f64,
}

#[derive(Debug, serde::Serialize, Clone)]
pub struct ShoegyResult {
    pub objects: Vec<QueryObjectResult>,
}

#[derive(Debug, serde::Serialize, Clone)]
pub struct QueryObjectResult {
    pub name: String,
    pub operation: String,
    pub graph: GraphResult,
}

#[derive(Debug, serde::Serialize, Clone)]
pub struct GraphResult {
    pub nodes: Vec<GraphNode>,
    pub edges: Vec<GraphEdge>,
}
