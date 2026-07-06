use std::collections::HashMap;

use serde::{Deserialize, Serialize};

//
// Core artifact envelope
//
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum Artifact {
    Graph(GraphArtifact),
    Table(TableArtifact),
    Flow(FlowArtifact),
    Geo(GeoArtifact),
    Metrics(MetricsArtifact),
    Comparison(ComparisonArtifact),
    RenderIntent(RenderIntent),
}

//
// Shared primitives
//

pub type Properties = HashMap<String, String>;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum Value {
    Null,
    String(String),
    Integer(i64),
    Float(f64),
    Boolean(bool),

    StringList(Vec<String>),
    IntegerList(Vec<i64>),
    FloatList(Vec<f64>),
}

//
// GRAPH
//

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GraphArtifact {
    pub nodes: Vec<GraphNode>,
    pub edges: Vec<GraphEdge>,

    // optional metadata
    pub layout_hint: Option<GraphLayout>,
    pub truncated: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GraphNode {
    pub id: String,
    pub label: String,
    pub kind: String,

    pub properties: Properties,

    // optional geo projection support
    pub lat: Option<f64>,
    pub lon: Option<f64>,

    // overlap / layering
    pub layers: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GraphEdge {
    pub id: String,

    pub source: String,
    pub target: String,

    pub kind: String,

    pub properties: Properties,

    pub weight: Option<f64>,

    pub layers: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum GraphLayout {
    Force,
    Radial,
    Geo,
    Hierarchical,
}

//
// TABLE
//

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TableArtifact {
    pub columns: Vec<TableColumn>,
    pub rows: Vec<TableRow>,

    pub truncated: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TableColumn {
    pub name: String,
    pub datatype: TableDataType,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum TableDataType {
    String,
    Integer,
    Float,
    Boolean,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TableRow {
    pub values: Vec<Value>,
}

//
// FLOW
//

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FlowArtifact {
    pub flows: Vec<FlowRecord>,

    pub truncated: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FlowRecord {
    pub id: String,

    // origin
    pub from_id: String,
    pub from_label: String,

    pub from_lat: f64,
    pub from_lon: f64,

    // destination
    pub to_id: String,
    pub to_label: String,

    pub to_lat: f64,
    pub to_lon: f64,

    // analytical weight
    pub magnitude: f64,

    // optional metrics
    pub count: Option<u64>,
    pub average: Option<f64>,

    pub properties: Properties,
}

//
// GEO
//

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GeoArtifact {
    pub features: Vec<GeoFeature>,

    pub truncated: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GeoFeature {
    pub id: String,

    pub geometry: Geometry,

    pub properties: Properties,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum Geometry {
    Point(Point),

    LineString(LineString),

    Polygon(Polygon),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Point {
    pub lat: f64,
    pub lon: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LineString {
    pub points: Vec<Point>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Polygon {
    pub rings: Vec<Vec<Point>>,
}

//
// METRICS
//

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MetricsArtifact {
    pub metrics: Vec<Metric>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Metric {
    pub key: String,
    pub value: Value,

    pub description: Option<String>,
}

//
// COMPARISON
//

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ComparisonArtifact {
    pub comparison_type: ComparisonType,

    pub shared_nodes: Vec<String>,
    pub shared_edges: Vec<String>,

    pub unique_by_layer: HashMap<String, UniqueLayerSet>,

    pub overlap_scores: Vec<OverlapScore>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum ComparisonType {
    Overlap,
    Difference,
    Similarity,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UniqueLayerSet {
    pub node_ids: Vec<String>,
    pub edge_ids: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OverlapScore {
    pub entity_id: String,

    pub layer_count: usize,

    pub layers: Vec<String>,
}

//
// RENDER INTENT
//

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum RenderIntent {
    Graph(RenderGraphIntent),

    Map(RenderMapIntent),

    Table(RenderTableIntent),

    Metrics(RenderMetricsIntent),
}

//
// GRAPH RENDER
//

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RenderGraphIntent {
    pub layout: GraphLayout,

    pub color_by: Option<String>,

    pub highlight_overlap: bool,
}

//
// MAP RENDER
//

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum RenderMapIntent {
    Points {
        size_by: Option<String>,
        color_by: Option<String>,
    },

    Flow {
        size_by: Option<String>,
        color_by: Option<String>,
    },

    Heatmap {
        weight_by: String,
    },
}

//
// TABLE RENDER
//

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RenderTableIntent {
    pub default_sort: Option<String>,

    pub page_size: Option<usize>,
}

//
// METRICS RENDER
//

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RenderMetricsIntent {
    pub style: MetricsStyle,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum MetricsStyle {
    Cards,
    Compact,
    Detailed,
}
