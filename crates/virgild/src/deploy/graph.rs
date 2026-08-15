use crate::proto::domain::{ResourceOwner, Topology, TopologyEdge, TopologyNode};
use std::collections::BTreeMap;
use virlang::{ComponentManifest, VirlangManifest};

pub fn topology(manifest: &VirlangManifest) -> anyhow::Result<Topology> {
    anyhow::ensure!(
        manifest.subsystems.len() == 1,
        "topology requires exactly one subsystem"
    );
    let subsystem = &manifest.subsystems[0];
    let components = manifest
        .components
        .iter()
        .map(|c| (c.id.as_str(), c))
        .collect::<BTreeMap<_, _>>();
    let mut builder = GraphBuilder::default();
    builder.nodes.push(TopologyNode {
        id: subsystem.id.clone(),
        kind: "subsystem".into(),
        detail: serde_json::to_value(subsystem)?,
    });
    for contract in &subsystem.external_inputs {
        let id = format!("input:{contract}");
        builder
            .nodes
            .push(boundary(&id, "external_input", contract));
        add(&mut builder.producers, contract, &id);
    }
    for contract in &subsystem.external_outputs {
        let id = format!("output:{contract}");
        builder
            .nodes
            .push(boundary(&id, "external_output", contract));
        add(&mut builder.consumers, contract, &id);
    }
    for binding in &subsystem.components {
        let component = components
            .get(binding.component.as_str())
            .copied()
            .ok_or_else(|| anyhow::anyhow!("missing bound component `{}`", binding.component))?;
        builder.component(component)?;
    }
    Ok(builder.finish())
}

#[derive(Default)]
struct GraphBuilder {
    nodes: Vec<TopologyNode>,
    producers: BTreeMap<String, Vec<String>>,
    consumers: BTreeMap<String, Vec<String>>,
    resources: Vec<ResourceOwner>,
}
impl GraphBuilder {
    fn component(&mut self, c: &ComponentManifest) -> anyhow::Result<()> {
        let kind = c.component_type.folder().trim_end_matches('s');
        self.nodes.push(TopologyNode {
            id: c.id.clone(),
            kind: kind.into(),
            detail: serde_json::to_value(c)?,
        });
        for contract in &c.emits {
            add(&mut self.producers, contract, &c.id)
        }
        for contract in &c.accepts {
            add(&mut self.consumers, contract, &c.id)
        }
        for resource in &c.writes {
            self.resources.push(ResourceOwner {
                resource: resource.clone(),
                owner_id: c.id.clone(),
                owner_kind: kind.into(),
            });
        }
        Ok(())
    }
    fn finish(self) -> Topology {
        let mut edges = Vec::new();
        for (contract, producers) in self.producers {
            if let Some(consumers) = self.consumers.get(&contract) {
                for producer in producers {
                    for consumer in consumers {
                        edges.push(TopologyEdge {
                            contract: contract.clone(),
                            producer: producer.clone(),
                            consumer: consumer.clone(),
                        });
                    }
                }
            }
        }
        Topology {
            nodes: self.nodes,
            edges,
            resources: self.resources,
        }
    }
}
fn add(map: &mut BTreeMap<String, Vec<String>>, contract: &str, node: &str) {
    map.entry(contract.into()).or_default().push(node.into())
}
fn boundary(id: &str, kind: &str, contract: &str) -> TopologyNode {
    TopologyNode {
        id: id.into(),
        kind: kind.into(),
        detail: serde_json::json!({"contract":contract}),
    }
}
