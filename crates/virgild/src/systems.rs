use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use virlang::{ManifestDeclaration, VirlangManifest};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Topology {
    pub nodes: Vec<TopologyNode>,
    pub edges: Vec<TopologyEdge>,
    pub resources: Vec<ResourceOwner>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TopologyNode {
    pub id: String,
    pub kind: String,
    pub detail: serde_json::Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TopologyEdge {
    pub contract: String,
    pub producer: String,
    pub consumer: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResourceOwner {
    pub resource: String,
    pub owner_id: String,
    pub owner_kind: String,
}

/// Virgild derives and persists the canonical topology. Vdeploy may report
/// runtime placement/status, but it never replaces this declared graph.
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

#[cfg(test)]
mod tests {
    use super::*;
    use virlang::{CompileOptions, LanguageProfile};

    #[test]
    fn topology_connects_contract_producers_to_consumers() {
        let source = r#"
component demo.component {
    implements: virgil:vact@1.0.0
    version: 1.0.0
    abi: virgil:vact@1.0.0
    accepts: [document.raw, fact.candidate]
    emits: [fact.candidate, fact.stable]
}

subsystem demo {
    version: 1.0.0
    document_types: [budget]
    external_inputs: [document.raw]
    external_outputs: [fact.stable]
    lanes: [extract, compile]
    scope: tenant
}

lane extract {
    subsystem: demo
    class: target
    engine: vact
    components: [demo.component@1.0.0]
    accepts: [document.raw]
    emits: [fact.candidate]
    minimum_replicas: 1
    maximum_replicas: 2
    concurrency: 1
    ordering: unordered
    audit_subject: virgil.audit.demo.extract
    audit_failure: required
}

lane compile {
    subsystem: demo
    class: enrichment
    engine: vact
    components: [demo.component@1.0.0]
    accepts: [fact.candidate]
    emits: [fact.stable]
    minimum_replicas: 1
    maximum_replicas: 1
    concurrency: 1
    ordering: unordered
    audit_subject: virgil.audit.demo.compile
    audit_failure: required
}
                            "#;
        let manifest =
            virlang::compile(source, CompileOptions::system(LanguageProfile::Virgil)).unwrap();
        let graph = topology(&manifest).unwrap();
        assert!(
            graph
                .edges
                .iter()
                .any(|edge| edge.contract == "fact.candidate"
                    && edge.producer == "extract"
                    && edge.consumer == "compile")
        );
    }
}
