use std::collections::{BTreeMap, BTreeSet};

use valang::{BlueprintRef, ComponentManifest, SystemManifest, ValangManifest, WorldManifest};

use crate::proto::domain::{ResourceOwner, Topology, TopologyEdge, TopologyNode};

/// Builds the ECS access graph for one world. Read edges point from
/// components/blueprints to systems; write edges point from systems to
/// components/blueprints.
///
/// Schema v3 required every `reads`/`writes` target to be a `component`
/// declared inline in the same file, so a missing lookup was always a bug.
/// The redefined language drops that requirement: `reads`/`writes` mostly
/// name a Virgil-resolved blueprint or fact (`tracked-company`,
/// `annual-revenue@1.0.0`) that VGate resolves elsewhere, not a component
/// this file declares. A target that *does* match a locally declared
/// `component` still gets a full "component" node (its schema, storage,
/// etc.); anything else gets a lighter "blueprint" node carrying the bare
/// reference, rather than failing the whole topology build.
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
    let mut resource_nodes = BTreeSet::new();
    for binding in &world.systems {
        let system = systems
            .get(binding.system.as_str())
            .copied()
            .ok_or_else(|| anyhow::anyhow!("missing bound system `{}`", binding.system))?;
        graph.nodes.push(system_node(system)?);

        // `reads` (a list of `BlueprintRef`, possibly versioned) and the
        // `match` composition query (plain, unversioned names) are both
        // read-edges into this system; fold them into one deduplicated set
        // of references before drawing edges.
        let reads = system
            .reads
            .iter()
            .cloned()
            .chain(match_names(&system.r#match.all))
            .chain(match_names(&system.r#match.any))
            .chain(match_names(&system.r#match.changed))
            .collect::<BTreeSet<_>>();
        for reference in &reads {
            let resource_id =
                add_resource_node(&mut graph, &mut resource_nodes, &components, reference)?;
            graph.edges.push(TopologyEdge {
                contract: resource_id.clone(),
                producer: resource_id,
                consumer: system.id.clone(),
            });
        }
        for reference in &system.writes {
            let resource_id =
                add_resource_node(&mut graph, &mut resource_nodes, &components, reference)?;
            graph.edges.push(TopologyEdge {
                contract: resource_id.clone(),
                producer: system.id.clone(),
                consumer: resource_id.clone(),
            });
            graph.resources.push(ResourceOwner {
                resource: resource_id,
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

fn match_names(names: &[String]) -> impl Iterator<Item = BlueprintRef> + '_ {
    names.iter().cloned().map(BlueprintRef::unversioned)
}

/// Adds a node for one read/write target, if not already present, and
/// returns the stable id edges should reference: the declared component's
/// bare id when `reference` names one, otherwise the blueprint reference
/// rendered as `name` or `name@version`.
fn add_resource_node(
    graph: &mut Topology,
    seen: &mut BTreeSet<String>,
    components: &BTreeMap<&str, &ComponentManifest>,
    reference: &BlueprintRef,
) -> anyhow::Result<String> {
    if let Some(component) = components.get(reference.name.as_str()).copied() {
        if seen.insert(component.id.clone()) {
            graph.nodes.push(TopologyNode {
                id: component.id.clone(),
                kind: "component".into(),
                detail: serde_json::to_value(component)?,
            });
        }
        return Ok(component.id.clone());
    }
    let id = reference.render();
    if seen.insert(id.clone()) {
        graph.nodes.push(TopologyNode {
            id: id.clone(),
            kind: "blueprint".into(),
            detail: serde_json::to_value(reference)?,
        });
    }
    Ok(id)
}

fn system_node(system: &SystemManifest) -> anyhow::Result<TopologyNode> {
    Ok(TopologyNode {
        id: system.id.clone(),
        kind: "system".into(),
        detail: serde_json::to_value(system)?,
    })
}
