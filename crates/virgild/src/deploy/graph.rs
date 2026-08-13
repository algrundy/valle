use std::collections::BTreeMap;

use virlang::{DeclarationKind as Kind, ManifestDeclaration, VirlangManifest};

use crate::proto::domain::{ResourceOwner, Topology, TopologyEdge, TopologyNode};

pub fn topology(manifest: &VirlangManifest) -> anyhow::Result<Topology> {
    GraphBuilder::from_manifest(manifest)?.finish()
}

struct GraphBuilder {
    nodes: Vec<TopologyNode>,
    producers: BTreeMap<String, Vec<String>>,
    consumers: BTreeMap<String, Vec<String>>,
    resources: Vec<ResourceOwner>,
}

impl GraphBuilder {
    fn from_manifest(manifest: &VirlangManifest) -> anyhow::Result<Self> {
        let mut builder = Self {
            nodes: Vec::new(),
            producers: BTreeMap::new(),
            consumers: BTreeMap::new(),
            resources: Vec::new(),
        };
        for declaration in &manifest.declarations {
            builder.add(declaration)?;
        }
        Ok(builder)
    }

    fn add(&mut self, declaration: &ManifestDeclaration) -> anyhow::Result<()> {
        match declaration.kind {
            Kind::Subsystem => self.add_subsystem(declaration)?,
            Kind::Lane => self.add_processing_node(declaration, false)?,
            Kind::Authority => self.add_processing_node(declaration, true)?,
            Kind::Projector => self.add_projector(declaration)?,
            _ => {}
        }
        Ok(())
    }

    fn add_subsystem(&mut self, declaration: &ManifestDeclaration) -> anyhow::Result<()> {
        self.nodes.push(node(declaration)?);
        for contract in contracts(declaration, "external_inputs") {
            let id = format!("input:{contract}");
            self.nodes
                .push(boundary_node(&id, "external_input", contract));
            add_contract(&mut self.producers, contract, &id);
        }
        for contract in contracts(declaration, "external_outputs") {
            let id = format!("output:{contract}");
            self.nodes
                .push(boundary_node(&id, "external_output", contract));
            add_contract(&mut self.consumers, contract, &id);
        }
        Ok(())
    }

    fn add_processing_node(
        &mut self,
        declaration: &ManifestDeclaration,
        owns_resource: bool,
    ) -> anyhow::Result<()> {
        self.nodes.push(node(declaration)?);
        self.add_contracts(declaration, "emits", true);
        self.add_contracts(declaration, "accepts", false);
        if owns_resource {
            self.resources.push(owner(declaration)?);
        }
        Ok(())
    }

    fn add_projector(&mut self, declaration: &ManifestDeclaration) -> anyhow::Result<()> {
        self.nodes.push(node(declaration)?);
        self.add_contracts(declaration, "accepts", false);
        self.resources.push(owner(declaration)?);
        Ok(())
    }

    fn add_contracts(&mut self, declaration: &ManifestDeclaration, field: &str, produces: bool) {
        let registry = if produces {
            &mut self.producers
        } else {
            &mut self.consumers
        };
        for contract in contracts(declaration, field) {
            add_contract(registry, contract, &declaration.id);
        }
    }

    fn finish(self) -> anyhow::Result<Topology> {
        let mut edges = Vec::new();
        for (contract, producers) in self.producers {
            let Some(consumers) = self.consumers.get(&contract) else {
                continue;
            };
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
        Ok(Topology {
            nodes: self.nodes,
            edges,
            resources: self.resources,
        })
    }
}

fn add_contract(registry: &mut BTreeMap<String, Vec<String>>, contract: &str, node: &str) {
    registry
        .entry(contract.into())
        .or_default()
        .push(node.into());
}

fn node(declaration: &ManifestDeclaration) -> anyhow::Result<TopologyNode> {
    Ok(TopologyNode {
        id: declaration.id.clone(),
        kind: declaration.kind.as_str().into(),
        detail: serde_json::to_value(&declaration.fields)?,
    })
}

fn boundary_node(id: &str, kind: &str, contract: &str) -> TopologyNode {
    TopologyNode {
        id: id.into(),
        kind: kind.into(),
        detail: serde_json::json!({"contract": contract}),
    }
}

fn owner(declaration: &ManifestDeclaration) -> anyhow::Result<ResourceOwner> {
    Ok(ResourceOwner {
        resource: declaration
            .text("owns")
            .ok_or_else(|| anyhow::anyhow!("{} has no text field `owns`", declaration.id))?
            .into(),
        owner_id: declaration.id.clone(),
        owner_kind: declaration.kind.as_str().into(),
    })
}

fn contracts<'a>(declaration: &'a ManifestDeclaration, field: &str) -> &'a [String] {
    declaration.list(field).unwrap_or_default()
}
