use std::collections::BTreeSet;

use serde::Serialize;
use valang::{
    NodeKind, ValangManifest, WorldGraph, WorldManifest, collapsed_resource_ids, derive_world_graph,
};

use crate::proto::domain::{ResourceOwner, Topology, TopologyEdge, TopologyNode};

/// Builds the system access graph for one world by deriving the shared
/// shared Valang world graph and translating it into this crate's deployment
/// types. Read edges point from components/blueprints to systems; write
/// edges point from systems to components/blueprints.
///
/// All traversal, deduplication, reference resolution, and ordering rules
/// live in `valang::graph`. This function only applies Valled's own
/// identity on top: a resource that names a locally declared legacy
/// `component` is identified by the component's bare id (the historical
/// collapse that drops the version from the node/edge id, since schema v3
/// required read/write targets to be inline declarations), then nodes and
/// edges are re-deduplicated for references that collapsed onto the same
/// id. VAPI keeps the rendered, versioned identity instead.
pub fn topology(manifest: &ValangManifest, world: &WorldManifest) -> anyhow::Result<Topology> {
    to_topology(&derive_world_graph(manifest, world)?)
}

fn to_topology(graph: &WorldGraph) -> anyhow::Result<Topology> {
    let collapsed = collapsed_resource_ids(graph);
    let valled_id = |id: &str| {
        collapsed
            .get(id)
            .map_or_else(|| id.to_string(), String::clone)
    };

    let mut nodes: Vec<TopologyNode> = Vec::new();
    let mut emitted: BTreeSet<(String, String)> = BTreeSet::new();
    for node in &graph.nodes {
        let (id, kind, detail) = match &node.kind {
            NodeKind::World(world) => (node.id.clone(), "world", to_value(&**world)?),
            NodeKind::System(system) => (node.id.clone(), "system", to_value(&**system)?),
            NodeKind::Resource(resource) => match &resource.declared {
                Some(component) => (valled_id(&node.id), "component", to_value(component)?),
                None => (
                    valled_id(&node.id),
                    "blueprint",
                    to_value(&resource.reference)?,
                ),
            },
        };
        if emitted.insert((id.clone(), kind.into())) {
            nodes.push(TopologyNode {
                id,
                kind: kind.into(),
                detail,
            });
        }
    }

    let mut edges: Vec<TopologyEdge> = graph
        .edges
        .iter()
        .map(|edge| {
            let contract = valled_id(&edge.contract);
            // The resource endpoint of an edge is the one the contract names;
            // the other endpoint is always the system id, which is never
            // remapped. (A system id that string-matches a resource is
            // unaffected because both spellings collapse to the same id.)
            let (producer, consumer) = if edge.source == edge.contract {
                (contract.clone(), edge.target.clone())
            } else {
                (edge.source.clone(), contract.clone())
            };
            TopologyEdge {
                contract,
                producer,
                consumer,
            }
        })
        .collect();
    edges.sort_by(|left, right| {
        (&left.contract, &left.producer, &left.consumer).cmp(&(
            &right.contract,
            &right.producer,
            &right.consumer,
        ))
    });
    edges.dedup_by(|left, right| {
        left.contract == right.contract
            && left.producer == right.producer
            && left.consumer == right.consumer
    });

    let resources = graph
        .resource_writers
        .iter()
        .map(|writer| ResourceOwner {
            resource: valled_id(&writer.resource_id),
            owner_id: writer.system_id.clone(),
            owner_kind: "system".into(),
        })
        .collect();

    Ok(Topology {
        nodes,
        edges,
        resources,
    })
}

fn to_value(value: &impl Serialize) -> anyhow::Result<serde_json::Value> {
    Ok(serde_json::to_value(value)?)
}
