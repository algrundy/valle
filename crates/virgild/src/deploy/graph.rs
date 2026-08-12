use std::collections::BTreeMap;

use virlang::{DeclarationKind as Kind, ManifestDeclaration, VirlangManifest};

use crate::proto::domain::{ResourceOwner, Topology, TopologyEdge, TopologyNode};

pub fn topology(manifest: &VirlangManifest) -> anyhow::Result<Topology> {
    let mut nodes = Vec::new();
    let mut producers = BTreeMap::<String, Vec<String>>::new();
    let mut consumers = BTreeMap::<String, Vec<String>>::new();
    let mut resources = Vec::new();

    for declaration in &manifest.declarations {
        match declaration.kind {
            Kind::Subsystem => {
                nodes.push(node(declaration));
                for contract in list(declaration, "external_inputs") {
                    let id = format!("input:{contract}");
                    nodes.push(TopologyNode {
                        id: id.clone(),
                        kind: "external_input".into(),
                        detail: serde_json::json!({"contract": contract}),
                    });
                    producers.entry(contract.clone()).or_default().push(id);
                }
                for contract in list(declaration, "external_outputs") {
                    let id = format!("output:{contract}");
                    nodes.push(TopologyNode {
                        id: id.clone(),
                        kind: "external_output".into(),
                        detail: serde_json::json!({"contract": contract}),
                    });
                    consumers.entry(contract.clone()).or_default().push(id);
                }
            }
            Kind::Lane | Kind::Authority => {
                nodes.push(node(declaration));
                for contract in list(declaration, "emits") {
                    producers
                        .entry(contract.clone())
                        .or_default()
                        .push(declaration.id.clone());
                }
                for contract in list(declaration, "accepts") {
                    consumers
                        .entry(contract.clone())
                        .or_default()
                        .push(declaration.id.clone());
                }
                if declaration.kind == Kind::Authority {
                    resources.push(owner(declaration));
                }
            }
            Kind::Projector => {
                nodes.push(node(declaration));
                for contract in list(declaration, "accepts") {
                    consumers
                        .entry(contract.clone())
                        .or_default()
                        .push(declaration.id.clone());
                }
                resources.push(owner(declaration));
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

fn node(declaration: &ManifestDeclaration) -> TopologyNode {
    TopologyNode {
        id: declaration.id.clone(),
        kind: declaration.kind.as_str().into(),
        detail: serde_json::to_value(&declaration.fields)
            .expect("validated manifest fields are serializable"),
    }
}

fn owner(declaration: &ManifestDeclaration) -> ResourceOwner {
    ResourceOwner {
        resource: declaration
            .text("owns")
            .expect("validated owner has owns field")
            .into(),
        owner_id: declaration.id.clone(),
        owner_kind: declaration.kind.as_str().into(),
    }
}

fn list<'a>(declaration: &'a ManifestDeclaration, field: &str) -> &'a [String] {
    declaration.list(field).unwrap_or_default()
}
