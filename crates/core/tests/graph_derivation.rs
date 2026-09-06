use valang::{CompileOptions, LanguageProfile, ValangManifest, compile};
use vspace::{GraphError, GraphNode, NodeKind, ResourceNode, WorldGraph, derive_world_graph};

fn compiled(source: &str) -> ValangManifest {
    compile(source, CompileOptions::system(LanguageProfile::Valle)).expect("source must compile")
}

fn derive(source: &str) -> WorldGraph {
    let manifest = compiled(source);
    derive_world_graph(&manifest, &manifest.worlds[0]).expect("derivation must succeed")
}

fn resource<'a>(graph: &'a WorldGraph, id: &str) -> &'a ResourceNode {
    graph
        .nodes
        .iter()
        .find_map(|node| if node.id == id { node.resource() } else { None })
        .unwrap_or_else(|| panic!("resource node `{id}` missing from {:?}", ids(&graph.nodes)))
}

fn ids(nodes: &[GraphNode]) -> Vec<&str> {
    nodes.iter().map(|node| node.id.as_str()).collect()
}

fn edge_count(graph: &WorldGraph, source: &str, target: &str) -> usize {
    graph
        .edges
        .iter()
        .filter(|edge| edge.source == source && edge.target == target)
        .count()
}

#[test]
fn linear_pipeline_chains_resource_and_system_nodes() {
    let graph = derive(
        r#"
system fetch {
 version: 1.0.0
 uses: virgil:x@1.0.0
 reads: [source-doc]
 writes: [candidate]
}
system compile {
 version: 1.0.0
 uses: virgil:y@1.0.0
 reads: [candidate]
 writes: [answer@1.0.0]
}
world demo {
 version: 1.0.0
 systems: [fetch@1.0.0, compile@1.0.0]
}
"#,
    );

    // resource → system for reads, system → resource for writes.
    assert_eq!(edge_count(&graph, "source-doc", "fetch"), 1);
    assert_eq!(edge_count(&graph, "fetch", "candidate"), 1);
    assert_eq!(edge_count(&graph, "candidate", "compile"), 1);
    assert_eq!(edge_count(&graph, "compile", "answer@1.0.0"), 1);

    let candidate = resource(&graph, "candidate");
    assert!(candidate.read && candidate.written);
    let source_doc = resource(&graph, "source-doc");
    assert!(source_doc.read && !source_doc.written);
    let answer = resource(&graph, "answer@1.0.0");
    assert!(answer.written && !answer.read);
}

#[test]
fn one_writer_feeds_two_parallel_consumers() {
    let graph = derive(
        r#"
system producer {
 version: 1.0.0
 uses: virgil:p@1.0.0
 reads: [raw]
 writes: [shared]
}
system left-consumer {
 version: 1.0.0
 uses: virgil:l@1.0.0
 reads: [shared]
 writes: [left-out]
}
system right-consumer {
 version: 1.0.0
 uses: virgil:r@1.0.0
 reads: [shared]
 writes: [right-out]
}
world fanout {
 version: 1.0.0
 systems: [producer@1.0.0, left-consumer@1.0.0, right-consumer@1.0.0]
}
"#,
    );

    assert_eq!(edge_count(&graph, "shared", "left-consumer"), 1);
    assert_eq!(edge_count(&graph, "shared", "right-consumer"), 1);
    let shared = resource(&graph, "shared");
    assert!(shared.read && shared.written);
    // Both consumers see the same single node, not one per edge.
    assert_eq!(
        graph
            .nodes
            .iter()
            .filter(|node| node.id == "shared")
            .count(),
        1
    );
    // Each write records ownership by its writing system.
    assert_eq!(
        graph
            .resource_writers
            .iter()
            .filter(|writer| writer.resource_id == "shared")
            .map(|writer| writer.system_id.as_str())
            .collect::<Vec<_>>(),
        vec!["producer"]
    );
}

#[test]
fn two_inputs_feed_one_consumer() {
    let graph = derive(
        r#"
system joiner {
 version: 1.0.0
 uses: virgil:j@1.0.0
 reads: [left-in, right-in]
 writes: [joined]
}
world join {
 version: 1.0.0
 systems: [joiner@1.0.0]
}
"#,
    );

    assert_eq!(edge_count(&graph, "left-in", "joiner"), 1);
    assert_eq!(edge_count(&graph, "right-in", "joiner"), 1);
    assert_eq!(edge_count(&graph, "joiner", "joined"), 1);
}

#[test]
fn a_resource_named_by_reads_and_match_produces_one_node_and_edge() {
    let graph = derive(
        r#"
system worker {
 version: 1.0.0
 uses: virgil:w@1.0.0
 match: {
     all: [trigger]
     any: [trigger]
     changed: [trigger]
 }
 reads: [trigger]
 writes: [done]
}
world dedup {
 version: 1.0.0
 systems: [worker@1.0.0]
}
"#,
    );

    assert_eq!(edge_count(&graph, "trigger", "worker"), 1);
    assert_eq!(
        graph
            .nodes
            .iter()
            .filter(|node| node.id == "trigger")
            .count(),
        1
    );
}

#[test]
fn match_none_is_not_an_edge() {
    let graph = derive(
        r#"
system worker {
 version: 1.0.0
 uses: virgil:w@1.0.0
 match: {
     none: [forbidden]
 }
 writes: [done]
}
world negation {
 version: 1.0.0
 systems: [worker@1.0.0]
}
"#,
    );

    assert!(graph.nodes.iter().all(|node| node.id != "forbidden"));
    assert!(graph.edges.iter().all(|edge| edge.contract != "forbidden"));
}

#[test]
fn versioned_blueprint_references_are_preserved() {
    let graph = derive(
        r#"
system compiler {
 version: 1.0.0
 uses: virgil:fact-compiler@1.0.0
 role: fact-compiler
 reads: [financial-candidate@2.5.0]
 writes: [annual-revenue@1.0.0]
}
world facts {
 version: 1.0.0
 facts: [annual-revenue@1.0.0]
 systems: [compiler@1.0.0]
}
"#,
    );

    let fact = resource(&graph, "annual-revenue@1.0.0");
    assert_eq!(fact.reference.name, "annual-revenue");
    assert_eq!(fact.reference.version.as_deref(), Some("1.0.0"));
    assert!(fact.declared.is_none());
    assert!(
        fact.fact,
        "a fact-compiler writer must flag its output as a fact"
    );
    let input = resource(&graph, "financial-candidate@2.5.0");
    assert_eq!(input.reference.version.as_deref(), Some("2.5.0"));
    assert!(!input.fact);
}

#[test]
fn locally_declared_components_are_distinguished_from_external_references() {
    let graph = derive(
        r#"
component raw {
 version: 1.0.0
 schema: "valle:raw@1"
}
system legacy {
 version: 1.0.0
 uses: virgil:l@1.0.0
 reads: [raw]
 writes: [external-doc]
}
world mixed {
 version: 1.0.0
 systems: [legacy@1.0.0]
}
"#,
    );

    let raw = resource(&graph, "raw");
    let declared = raw
        .declared
        .as_ref()
        .expect("raw is declared in this manifest");
    assert_eq!(declared.id, "raw");
    assert_eq!(declared.schema, "valle:raw@1");

    let external = resource(&graph, "external-doc");
    assert!(external.declared.is_none());

    // A versioned reference to a declared component stays its own node
    // (VAPI's rendered identity), while the shared graph still records the
    // component so Valled can collapse onto the bare id.
    let graph = derive(
        r#"
component raw {
 version: 1.0.0
 schema: "valle:raw@1"
}
system legacy {
 version: 1.0.0
 uses: virgil:l@1.0.0
 writes: [raw@2.0.0]
}
world mixed {
 version: 1.0.0
 systems: [legacy@1.0.0]
}
"#,
    );
    assert_eq!(edge_count(&graph, "legacy", "raw@2.0.0"), 1);
    let versioned = resource(&graph, "raw@2.0.0");
    assert_eq!(
        versioned.reference.version.as_deref(),
        Some("2.0.0"),
        "the versioned reference must survive intact"
    );
    assert!(
        versioned.declared.is_some(),
        "the component match is recorded"
    );
    assert_eq!(
        versioned.collapsed_id(),
        "raw",
        "Valled's bare component id remains derivable"
    );
}

#[test]
fn versioned_and_unversioned_references_to_a_component_stay_distinct() {
    // Regression (review finding): VAPI keys blueprint nodes by the
    // rendered reference and never consults declared components, so the
    // shared graph must not collapse `raw@1.0.0` onto the bare component
    // id `raw`. Both spellings coexist as distinct nodes with their own
    // read/write flags; the collapse is exposed as data
    // (`collapsed_id`), applied only by Valled's converter.
    let graph = derive(
        r#"
component raw {
 version: 1.0.0
 schema: "valle:raw@1"
}
system writer {
 version: 1.0.0
 uses: virgil:w@1.0.0
 writes: [raw@1.0.0]
}
system reader {
 version: 1.0.0
 uses: virgil:r@1.0.0
 reads: [raw]
}
world demo {
 version: 1.0.0
 systems: [writer@1.0.0, reader@1.0.0]
}
"#,
    );

    let versioned = resource(&graph, "raw@1.0.0");
    assert!(versioned.written && !versioned.read);
    let bare = resource(&graph, "raw");
    assert!(bare.read && !bare.written);
    assert_eq!(bare.collapsed_id(), "raw");

    // The collapse mapping Valled consumes maps both onto the bare id.
    let collapsed = vspace::collapsed_resource_ids(&graph);
    assert_eq!(collapsed.get("raw@1.0.0").map(String::as_str), Some("raw"));
    assert_eq!(collapsed.get("raw").map(String::as_str), Some("raw"));

    assert_eq!(edge_count(&graph, "writer", "raw@1.0.0"), 1);
    assert_eq!(edge_count(&graph, "raw", "reader"), 1);
}

#[test]
fn ids_colliding_across_kinds_keep_every_node_and_flag() {
    // Regression (review finding): node dedup is per kind, so a resource
    // named like a system or like the world never swallows — or gets
    // swallowed by — the other node, and its flags are still recorded.
    let graph = derive(
        r#"
system widget {
 version: 1.0.0
 uses: virgil:w@1.0.0
 reads: [widget]
 writes: [report]
}
world report {
 version: 1.0.0
 systems: [widget@1.0.0]
}
"#,
    );

    let kinds_of = |id: &str| -> Vec<&'static str> {
        graph
            .nodes
            .iter()
            .filter(|node| node.id == id)
            .map(|node| match &node.kind {
                NodeKind::World(_) => "world",
                NodeKind::System(_) => "system",
                NodeKind::Resource(_) => "resource",
            })
            .collect()
    };
    assert_eq!(kinds_of("widget"), vec!["system", "resource"]);
    assert_eq!(kinds_of("report"), vec!["world", "resource"]);

    // The colliding resource nodes exist and carry their flags.
    assert!(resource(&graph, "widget").read);
    assert!(resource(&graph, "report").written);

    assert_eq!(edge_count(&graph, "widget", "widget"), 1);
    assert_eq!(edge_count(&graph, "widget", "report"), 1);
    assert_eq!(
        graph
            .resource_writers
            .iter()
            .map(|writer| (writer.resource_id.as_str(), writer.system_id.as_str()))
            .collect::<Vec<_>>(),
        vec![("report", "widget")]
    );
}

#[test]
fn missing_bound_system_is_a_typed_error() {
    let mut manifest = compiled(
        r#"
system real {
 version: 1.0.0
 uses: virgil:r@1.0.0
 writes: [out]
}
world demo {
 version: 1.0.0
 systems: [real@1.0.0]
}
"#,
    );
    manifest.worlds[0].systems.push(valang::SystemBinding {
        system: "ghost".into(),
        version: "9.9.9".into(),
    });
    let world = &manifest.worlds[0];

    let error =
        derive_world_graph(&manifest, world).expect_err("a binding with no declaration must fail");
    match error {
        GraphError::MissingSystem(missing) => {
            assert_eq!(missing.world_id, "demo");
            assert_eq!(missing.system_id, "ghost");
            assert_eq!(missing.version, "9.9.9");
            assert!(
                missing.to_string().contains("ghost"),
                "the message must name the missing system"
            );
        }
    }
}

#[test]
fn world_without_bindings_derives_to_a_single_world_node() {
    let graph = derive(
        r#"
world empty {
 version: 1.0.0
 systems: []
}
"#,
    );
    assert_eq!(graph.world_id, "empty");
    assert_eq!(ids(&graph.nodes), vec!["empty"]);
    assert!(matches!(graph.nodes[0].kind, NodeKind::World(_)));
    assert!(graph.edges.is_empty());
    assert!(graph.resource_writers.is_empty());
}

#[test]
fn node_and_edge_order_is_deterministic_and_documented() {
    let source = r#"
system zeta {
 version: 1.0.0
 uses: virgil:z@1.0.0
 reads: [b-shared, a-input]
 writes: [z-out]
}
system alpha {
 version: 1.0.0
 uses: virgil:a@1.0.0
 reads: [a-input]
 writes: [b-shared]
}
world ordered {
 version: 1.0.0
 systems: [alpha@1.0.0, zeta@1.0.0]
}
"#;
    let first = derive(source);
    let second = derive(source);
    assert_eq!(first, second, "derivation must be reproducible");

    // World first, then per binding in declaration order: the system node,
    // then its read resources (sorted by reference), then its writes.
    assert_eq!(
        ids(&first.nodes),
        vec!["ordered", "alpha", "a-input", "b-shared", "zeta", "z-out"]
    );

    // Edges are deduplicated and sorted by (contract, source, target).
    let keys: Vec<(&str, &str, &str)> = first
        .edges
        .iter()
        .map(|edge| {
            (
                edge.contract.as_str(),
                edge.source.as_str(),
                edge.target.as_str(),
            )
        })
        .collect();
    assert_eq!(
        keys,
        vec![
            ("a-input", "a-input", "alpha"),
            ("a-input", "a-input", "zeta"),
            ("b-shared", "alpha", "b-shared"),
            ("b-shared", "b-shared", "zeta"),
            ("z-out", "zeta", "z-out"),
        ]
    );
    assert!(
        first.edges.windows(2).all(|pair| pair[0] < pair[1]),
        "edges must be strictly sorted (deduplicated)"
    );
}

#[test]
fn every_world_gets_its_own_graph_from_one_manifest() {
    let manifest = compiled(
        r#"
system worker {
 version: 1.0.0
 uses: virgil:w@1.0.0
 writes: [done]
}
world alpha {
 version: 1.0.0
 systems: [worker@1.0.0]
}
world beta {
 version: 1.0.0
 systems: [worker@1.0.0]
}
"#,
    );
    let alpha = derive_world_graph(&manifest, &manifest.worlds[0]).unwrap();
    let beta = derive_world_graph(&manifest, &manifest.worlds[1]).unwrap();
    assert_eq!(alpha.world_id, "alpha");
    assert_eq!(beta.world_id, "beta");
    // Same systems and resources, different world nodes.
    assert_eq!(alpha.nodes.len(), beta.nodes.len());
    assert_eq!(alpha.edges, beta.edges);
    assert_ne!(ids(&alpha.nodes)[0], ids(&beta.nodes)[0]);
}
