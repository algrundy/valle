use std::collections::{BTreeMap, BTreeSet};

use valang::{ComponentManifest, SystemManifest, ValangManifest, WorldManifest};

use crate::proto::domain::{ResourceOwner, Topology, TopologyEdge, TopologyNode};

/// Builds the ECS access graph for one world. Read edges point from data
/// components to systems; write edges point from systems to data components.
pub fn topology(manifest: &ValangManifest, world: &WorldManifest) -> anyhow::Result<Topology> {
    let components = manifest
        .components
        .iter()
        .map(|component| (component.id.as_str(), component))
        .collect::<BTreeMap<_, _>>();
    let systems = manifest
        .systems
        .iter()
        .map(|system| (system.id.as_str(), system))
        .collect::<BTreeMap<_, _>>();
    let mut graph = Topology {
        nodes: vec![TopologyNode {
            id: world.id.clone(),
            kind: "world".into(),
            detail: serde_json::to_value(world)?,
        }],
        edges: vec![],
        resources: vec![],
    };
    let mut component_nodes = BTreeSet::new();
    for binding in &world.systems {
        let system = systems
            .get(binding.system.as_str())
            .copied()
            .ok_or_else(|| anyhow::anyhow!("missing bound system `{}`", binding.system))?;
        graph.nodes.push(system_node(system)?);
        let reads = system
            .reads
            .iter()
            .chain(&system.query.all)
            .chain(&system.query.any)
            .chain(&system.query.changed)
            .cloned()
            .collect::<BTreeSet<_>>();
        for component_id in reads {
            add_component_node(&mut graph, &mut component_nodes, &components, &component_id)?;
            graph.edges.push(TopologyEdge {
                contract: component_id.clone(),
                producer: component_id,
                consumer: system.id.clone(),
            });
        }
        for component_id in &system.writes {
            add_component_node(&mut graph, &mut component_nodes, &components, component_id)?;
            graph.edges.push(TopologyEdge {
                contract: component_id.clone(),
                producer: system.id.clone(),
                consumer: component_id.clone(),
            });
            graph.resources.push(ResourceOwner {
                resource: component_id.clone(),
                owner_id: system.id.clone(),
                owner_kind: "system".into(),
            });
        }
    }
    graph.edges.sort_by(|left, right| {
        (&left.contract, &left.producer, &left.consumer).cmp(&(
            &right.contract,
            &right.producer,
            &right.consumer,
        ))
    });
    graph.edges.dedup_by(|left, right| {
        left.contract == right.contract
            && left.producer == right.producer
            && left.consumer == right.consumer
    });
    Ok(graph)
}

fn add_component_node(
    graph: &mut Topology,
    seen: &mut BTreeSet<String>,
    components: &BTreeMap<&str, &ComponentManifest>,
    component_id: &str,
) -> anyhow::Result<()> {
    if !seen.insert(component_id.into()) {
        return Ok(());
    }
    let component = components
        .get(component_id)
        .copied()
        .ok_or_else(|| anyhow::anyhow!("missing component `{component_id}`"))?;
    graph.nodes.push(TopologyNode {
        id: component.id.clone(),
        kind: "component".into(),
        detail: serde_json::to_value(component)?,
    });
    Ok(())
}

fn system_node(system: &SystemManifest) -> anyhow::Result<TopologyNode> {
    Ok(TopologyNode {
        id: system.id.clone(),
        kind: "system".into(),
        detail: serde_json::to_value(system)?,
    })
}
