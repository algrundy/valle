use crate::vanilla::{
    gumcore_vanilla::artifact_vanilla::{
        ComparisonArtifact, FlowArtifact, GeoArtifact, GraphEdge, GraphNode, MetricsArtifact,
        RenderIntent, TableArtifact,
    },
    shoegy_vanilla::id_vanilla::{LayerId, QueryId},
};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type")]
pub enum ShoegyStream {
    QueryStarted {
        query_id: QueryId,
    },

    QueryFinished {
        query_id: QueryId,
    },

    LayerStarted {
        layer_id: LayerId,
        name: String,
    },

    LayerFinished {
        layer_id: LayerId,
    },

    GraphNodes {
        layer_id: LayerId,
        nodes: Vec<GraphNode>,
    },

    GraphEdges {
        layer_id: LayerId,
        edges: Vec<GraphEdge>,
    },

    TableChunk {
        layer_id: LayerId,
        table: TableArtifact,
    },

    FlowChunk {
        layer_id: LayerId,
        flow: FlowArtifact,
    },

    GeoChunk {
        layer_id: LayerId,
        geo: GeoArtifact,
    },

    MetricsChunk {
        layer_id: LayerId,
        metrics: MetricsArtifact,
    },

    ComparisonChunk {
        layer_id: LayerId,
        comparison: ComparisonArtifact,
    },

    RenderIntent {
        layer_id: LayerId,
        intent: RenderIntent,
    },

    Warning {
        layer_id: Option<LayerId>,
        message: String,
    },

    Error {
        layer_id: Option<LayerId>,
        message: String,
    },
}
