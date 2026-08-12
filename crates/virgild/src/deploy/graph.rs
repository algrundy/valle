use std::collections::BTreeMap;

use serde::Serialize;
use virlang::{ManifestDeclaration, VirlangManifest};

use crate::proto::domain::{ResourceOwner, Topology, TopologyEdge, TopologyNode};

pub fn topology(manifest: &VirlangManifest) -> anyhow::Result<Topology> {
    let mut nodes = Vec::new();
    let mut producers = BTreeMap::<String, Vec<String>>::new();
    let mut consumers = BTreeMap::<String, Vec<String>>::new();
    let mut resources = Vec::new();
    for declaration in &manifest.declarations {
        match declaration {
            ManifestDeclaration::Subsystem(value) => {
                nodes.push(node(&value.id, "subsystem", &value.plan)?);
                for contract in &value.plan.external_inputs {
                    let id = format!("input:{}", contract.0);
                    nodes.push(TopologyNode {
                        id: id.clone(),
                        kind: "external_input".into(),
                        detail: serde_json::json!({"contract": contract.0}),
                    });
                    producers.entry(contract.0.clone()).or_default().push(id);
                }
                for contract in &value.plan.external_outputs {
                    let id = format!("output:{}", contract.0);
                    nodes.push(TopologyNode {
                        id: id.clone(),
                        kind: "external_output".into(),
                        detail: serde_json::json!({"contract": contract.0}),
                    });
                    consumers.entry(contract.0.clone()).or_default().push(id);
                }
            }
            ManifestDeclaration::Lane(value) => {
                nodes.push(node(&value.id, "lane", &value.plan)?);
                for contract in &value.plan.emits {
                    producers
                        .entry(contract.0.clone())
                        .or_default()
                        .push(value.id.clone());
                }
                for contract in &value.plan.accepts {
                    consumers
                        .entry(contract.0.clone())
                        .or_default()
                        .push(value.id.clone());
                }
            }
            ManifestDeclaration::Authority(value) => {
                nodes.push(node(&value.id, "authority", &value.plan)?);
                for contract in &value.plan.emits {
                    producers
                        .entry(contract.0.clone())
                        .or_default()
                        .push(value.id.clone());
                }
                for contract in &value.plan.accepts {
                    consumers
                        .entry(contract.0.clone())
                        .or_default()
                        .push(value.id.clone());
                }
                resources.push(ResourceOwner {
                    resource: value.plan.owns.clone(),
                    owner_id: value.id.clone(),
                    owner_kind: "authority".into(),
                });
            }
            ManifestDeclaration::Projector(value) => {
                nodes.push(node(&value.id, "projector", &value.plan)?);
                for contract in &value.plan.accepts {
                    consumers
                        .entry(contract.0.clone())
                        .or_default()
                        .push(value.id.clone());
                }
                resources.push(ResourceOwner {
                    resource: value.plan.owns.clone(),
                    owner_id: value.id.clone(),
                    owner_kind: "projector".into(),
                });
            }
            _ => {}
        }
    }
    let mut edges = Vec::new();
    for (contract, producer_ids) in producers {
        for producer in producer_ids {
            for consumer in consumers.get(&contract).into_iter().flatten() {
                edges.push(TopologyEdge {
                    contract: contract.clone(),
                    producer: producer.clone(),
                    consumer: consumer.clone(),
                });
            }
        }
    }
    Ok(Topology {
        nodes,
        edges,
        resources,
    })
}

fn node<T: Serialize>(id: &str, kind: &str, plan: &T) -> anyhow::Result<TopologyNode> {
    Ok(TopologyNode {
        id: id.into(),
        kind: kind.into(),
        detail: serde_json::to_value(plan)?,
    })
}
