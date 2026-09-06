//! Deterministic derivation of a world graph from a Valang manifest.
//!
//! A *world graph* is the shared semantics both VAPI (builder canvas) and
//! Valled (deployment topology) used to derive independently from the same
//! manifest: the selected world, the systems it binds, the blueprints/facts
//! those systems read and write, and the directed access edges between them.
//!
//! Derivation rules:
//!
//! - Each bound system becomes one system node; the world itself becomes one
//!   world node.
//! - Every `reads` entry and every `match.all` / `match.any` /
//!   `match.changed` name becomes an incoming resource → system edge;
//!   every `writes` entry becomes an outgoing system → resource edge.
//! - A resource node is identified by the *rendered* reference — `name` or
//!   `name@version` — so a versioned reference stays a distinct node from an
//!   unversioned one of the same name. This is VAPI's identity rule; it never
//!   collapses versions.
//! - A reference that names a locally declared legacy `component` records
//!   that component in [`ResourceNode::declared`]. This module deliberately does
//!   *not* rewrite the node id to the component's bare id: Valled's
//!   historical rule (bare id wins) is one the *consumer* applies, via
//!   [`ResourceNode::collapsed_id`], so VAPI can keep the versioned id. Both
//!   identities are therefore representable from one shared graph.
//! - A resource written by a system whose `role` is `fact-compiler` is
//!   flagged `fact`, which is all VAPI needs to keep rendering compiled
//!   facts.
//! - Node identity is scoped per kind: a resource may share an id with a
//!   system or the world without one swallowing the other (both nodes are
//!   emitted, each with its own flags). Within a kind, nodes are deduplicated
//!   by id and ordered by first encounter — world first, then per binding:
//!   the system, its reads in sorted reference order, its writes in
//!   declaration order. Edges are deduplicated and sorted by
//!   `(contract, source, target)`.
//! - A binding that names a system absent from the manifest is a typed
//!   [`GraphError::MissingSystem`], never a panic.

use std::collections::{BTreeMap, BTreeSet};

use crate::{BlueprintRef, ComponentManifest, SystemManifest, ValangManifest, WorldManifest};

/// The single failure mode of graph derivation: a world binds a system the
/// manifest never declares. Consumers surface this as a diagnostic (VAPI)
/// or a rejected activation (Valled).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error(
    "world `{world_id}` binds system `{system_id}` (version `{version}`) \
     that is not declared in this manifest"
)]
pub struct MissingSystem {
    pub world_id: String,
    pub system_id: String,
    pub version: String,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum GraphError {
    #[error(transparent)]
    MissingSystem(#[from] MissingSystem),
}

/// One endpoint of an access edge. Read edges point resource → system,
/// write edges point system → resource; `contract` names the resource the
/// edge is about. All three ids are shared-transport ids in the graph's own
/// space — a resource endpoint by its rendered reference id — which
/// consumers may remap (Valled collapses resources onto declared component
/// ids via [`ResourceNode::collapsed_id`]).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct GraphEdge {
    pub contract: String,
    pub source: String,
    pub target: String,
}

/// A blueprint/fact reference any bound system reads or writes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResourceNode {
    /// The reference as written (name + optional version).
    pub reference: BlueprintRef,
    /// The locally declared legacy `component` this reference names, if
    /// any — otherwise the reference is an external blueprint VGate
    /// resolves elsewhere.
    pub declared: Option<ComponentManifest>,
    /// At least one bound system reads it.
    pub read: bool,
    /// At least one bound system writes it.
    pub written: bool,
    /// At least one `fact-compiler` system writes it.
    pub fact: bool,
}

impl ResourceNode {
    /// The rendered reference id (`name` or `name@version`) — the node's
    /// identity in this graph, and VAPI's canvas identity.
    pub fn rendered_id(&self) -> String {
        self.reference.render()
    }

    /// Valled's historical identity for this resource: the declared
    /// component's bare id when the reference names one (the version is
    /// dropped because schema v3 required read/write targets to be inline
    /// declarations), otherwise the rendered reference id. Distinct
    /// rendered references to the same component collapse onto one id, so
    /// consumers applying this rule must re-deduplicate their nodes and
    /// edges.
    pub fn collapsed_id(&self) -> String {
        self.declared
            .as_ref()
            .map_or_else(|| self.rendered_id(), |component| component.id.clone())
    }
}

/// Internal dedup namespace per node kind, so a system and a resource (or
/// the world) may share an id string without either swallowing the other.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum NodeKindTag {
    World,
    System,
    Resource,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NodeKind {
    /// The selected world itself, carrying its full declaration.
    World(Box<WorldManifest>),
    /// One system bound by the world.
    System(Box<SystemManifest>),
    /// One blueprint/fact referenced by the bound systems.
    Resource(ResourceNode),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GraphNode {
    pub id: String,
    pub kind: NodeKind,
}

impl GraphNode {
    pub fn resource(&self) -> Option<&ResourceNode> {
        match &self.kind {
            NodeKind::Resource(resource) => Some(resource),
            _ => None,
        }
    }
}

/// A resource and one of the systems that writes it, in walk order —
/// Valled's resource-ownership rows consume this directly (after mapping
/// `resource_id` through [`ResourceNode::collapsed_id`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResourceWriter {
    /// The written resource's rendered id — the graph's own identity for
    /// the [`ResourceNode`] this write created or marked.
    pub resource_id: String,
    pub system_id: String,
}

/// The derived graph for one world; see the module docs for the ordering
/// and deduplication guarantees.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorldGraph {
    pub world_id: String,
    pub nodes: Vec<GraphNode>,
    pub edges: Vec<GraphEdge>,
    pub resource_writers: Vec<ResourceWriter>,
}

/// Derives the graph for `world` against the systems and components
/// declared in `manifest`. Pure and deterministic: identical inputs always
/// produce an identical [`WorldGraph`].
pub fn derive_world_graph(
    manifest: &ValangManifest,
    world: &WorldManifest,
) -> Result<WorldGraph, GraphError> {
    let systems = manifest
        .systems
        .iter()
        .map(|system| (system.id.as_str(), system))
        .collect::<BTreeMap<_, _>>();
    let components = manifest
        .components
        .iter()
        .map(|component| (component.id.as_str(), component))
        .collect::<BTreeMap<_, _>>();

    let mut graph = WorldGraph {
        world_id: world.id.clone(),
        nodes: Vec::new(),
        edges: Vec::new(),
        resource_writers: Vec::new(),
    };
    // Node dedup is scoped per kind: a resource id must never swallow a
    // system or world node of the same name (or have its flags silently
    // dropped) on malformed-but-parseable input.
    let mut indexes: BTreeMap<(NodeKindTag, String), usize> = BTreeMap::new();
    let mut edges: BTreeSet<GraphEdge> = BTreeSet::new();

    graph.push_node(
        NodeKindTag::World,
        world.id.clone(),
        NodeKind::World(Box::new(world.clone())),
        &mut indexes,
    );

    for binding in &world.systems {
        let system = systems
            .get(binding.system.as_str())
            .ok_or_else(|| MissingSystem {
                world_id: world.id.clone(),
                system_id: binding.system.clone(),
                version: binding.version.clone(),
            })?;
        graph.push_node(
            NodeKindTag::System,
            system.id.clone(),
            NodeKind::System(Box::new((*system).clone())),
            &mut indexes,
        );

        // `reads` (possibly versioned) and the `match` composition query
        // (plain names) are both read edges into this system; fold them
        // into one deduplicated set before drawing edges.
        let reads = system
            .reads
            .iter()
            .cloned()
            .chain(match_names(&system.r#match.all))
            .chain(match_names(&system.r#match.any))
            .chain(match_names(&system.r#match.changed))
            .collect::<BTreeSet<_>>();

        for reference in &reads {
            let id = graph.push_resource(reference, &components, &mut indexes, |resource| {
                resource.read = true;
            });
            edges.insert(GraphEdge {
                contract: id.clone(),
                source: id,
                target: system.id.clone(),
            });
        }
        for reference in &system.writes {
            let is_fact_compiler = system.role.as_deref() == Some("fact-compiler");
            let id = graph.push_resource(reference, &components, &mut indexes, |resource| {
                resource.written = true;
                if is_fact_compiler {
                    resource.fact = true;
                }
            });
            edges.insert(GraphEdge {
                contract: id.clone(),
                source: system.id.clone(),
                target: id.clone(),
            });
            graph.resource_writers.push(ResourceWriter {
                resource_id: id,
                system_id: system.id.clone(),
            });
        }
    }

    graph.edges = edges.into_iter().collect();
    Ok(graph)
}

fn match_names(names: &[String]) -> impl Iterator<Item = BlueprintRef> + '_ {
    names.iter().cloned().map(BlueprintRef::unversioned)
}

/// The rendered ids of every resource node in `graph` that names a locally
/// declared component, mapped to that component's bare id — the collapse
/// mapping Valled applies to nodes, edges, and ownership rows, keyed by the
/// shared graph's rendered resource identity.
pub fn collapsed_resource_ids(graph: &WorldGraph) -> BTreeMap<String, String> {
    graph
        .nodes
        .iter()
        .filter_map(|node| node.resource().map(|resource| (&node.id, resource)))
        .filter(|(_, resource)| resource.declared.is_some())
        .map(|(rendered, resource)| (rendered.clone(), resource.collapsed_id()))
        .collect()
}

impl WorldGraph {
    fn push_node(
        &mut self,
        tag: NodeKindTag,
        id: String,
        kind: NodeKind,
        indexes: &mut BTreeMap<(NodeKindTag, String), usize>,
    ) {
        if indexes.contains_key(&(tag, id.clone())) {
            return;
        }
        indexes.insert((tag, id.clone()), self.nodes.len());
        self.nodes.push(GraphNode { id, kind });
    }

    /// Registers (or updates the flags of) one read/write target and returns
    /// the id edges reference it by: the *rendered* reference (`name` or
    /// `name@version`). A versioned reference to a declared component stays
    /// a distinct node here; Valled's bare-id collapse is applied by the
    /// consumer via [`ResourceNode::collapsed_id`], not in this graph, so
    /// VAPI keeps its versioned identity.
    fn push_resource(
        &mut self,
        reference: &BlueprintRef,
        components: &BTreeMap<&str, &ComponentManifest>,
        indexes: &mut BTreeMap<(NodeKindTag, String), usize>,
        mark: impl FnOnce(&mut ResourceNode),
    ) -> String {
        let declared = components.get(reference.name.as_str()).copied();
        let id = reference.render();
        let key = (NodeKindTag::Resource, id.clone());
        if let Some(&index) = indexes.get(&key) {
            if let NodeKind::Resource(resource) = &mut self.nodes[index].kind {
                mark(resource);
            }
        } else {
            let mut resource = ResourceNode {
                reference: reference.clone(),
                declared: declared.cloned(),
                read: false,
                written: false,
                fact: false,
            };
            mark(&mut resource);
            self.push_node(
                NodeKindTag::Resource,
                id.clone(),
                NodeKind::Resource(resource),
                indexes,
            );
        }
        id
    }
}
