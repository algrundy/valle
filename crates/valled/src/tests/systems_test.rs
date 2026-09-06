use crate::deploy::graph::topology;
use valang::{CompileOptions, LanguageProfile};

#[test]
fn topology_connects_component_reads_and_writes() {
    let source = r#"
component raw { version: 1.0.0
 schema: "valle:raw@1" }
component candidate { version: 1.0.0
 schema: "valle:candidate@1" }
component stable { version: 1.0.0
 schema: "valle:stable@1" }
system extract {
 version: 1.0.0
 uses: valle:extract@1.0.0
 match: {
     all: [raw]
 }
 reads: [raw]
 writes: [candidate]
}
system compile {
 version: 1.0.0
 uses: valle:compile@1.0.0
 match: {
     all: [candidate]
 }
 reads: [candidate]
 writes: [stable]
}
world demo {
 version: 1.0.0
 systems: [extract@1.0.0, compile@1.0.0]
}
"#;
    let manifest = valang::compile(source, CompileOptions::system(LanguageProfile::Valle)).unwrap();
    let graph = topology(&manifest, &manifest.worlds[0]).unwrap();
    assert!(graph.edges.iter().any(|edge| {
        edge.contract == "raw" && edge.producer == "raw" && edge.consumer == "extract"
    }));
    assert!(graph.edges.iter().any(|edge| {
        edge.contract == "candidate" && edge.producer == "extract" && edge.consumer == "candidate"
    }));
    assert!(graph.edges.iter().any(|edge| {
        edge.contract == "candidate" && edge.producer == "candidate" && edge.consumer == "compile"
    }));
    assert!(graph.edges.iter().any(|edge| {
        edge.contract == "stable" && edge.producer == "compile" && edge.consumer == "stable"
    }));
    assert_eq!(
        graph
            .nodes
            .iter()
            .filter(|node| node.kind == "system")
            .count(),
        2
    );
    assert_eq!(
        graph
            .nodes
            .iter()
            .filter(|node| node.kind == "component")
            .count(),
        3
    );
}

#[test]
fn topology_is_scoped_per_world() {
    let source = r#"
component raw { version: 1.0.0
 schema: "valle:raw@1" }
component normalized { version: 1.0.0
 schema: "valle:normalized@1" }
system normalize {
 version: 1.0.0
 uses: valle:normalize@1.0.0
 match: {
     all: [raw]
 }
 reads: [raw]
 writes: [normalized]
}
world alpha { version: 1.0.0
 systems: [normalize@1.0.0] }
world beta { version: 1.0.0
 systems: [normalize@1.0.0] }
"#;
    let manifest = valang::compile(source, CompileOptions::system(LanguageProfile::Valle)).unwrap();
    let alpha = topology(&manifest, &manifest.worlds[0]).unwrap();
    let beta = topology(&manifest, &manifest.worlds[1]).unwrap();
    assert!(alpha.nodes.iter().any(|node| node.id == "alpha"));
    assert!(!alpha.nodes.iter().any(|node| node.id == "beta"));
    assert!(beta.nodes.iter().any(|node| node.id == "beta"));
    assert!(!beta.nodes.iter().any(|node| node.id == "alpha"));
    assert!(alpha.nodes.iter().any(|node| node.id == "normalize"));
    assert!(beta.nodes.iter().any(|node| node.id == "normalize"));
}

#[test]
fn topology_falls_back_to_a_blueprint_node_for_unresolved_reads_and_writes() {
    // The redefined language's ordinary case: `reads`/`writes` name a
    // Virgil-resolved blueprint or fact, not a `component` declared inline
    // in this file. Topology must still build, with a lighter "blueprint"
    // node standing in for what VGate would otherwise resolve.
    let source = r#"
system fetch {
 version: 1.0.0
 uses: virgil:sec-edgar-target@1.0.0
 match: {
     all: [tracked-company]
 }
 reads: [tracked-company]
 writes: [sec-filing]
}
world sec-research {
 version: 1.0.0
 systems: [fetch@1.0.0]
}
"#;
    let manifest = valang::compile(source, CompileOptions::system(LanguageProfile::Valle)).unwrap();
    let graph = topology(&manifest, &manifest.worlds[0]).unwrap();
    assert!(graph.edges.iter().any(|edge| {
        edge.contract == "tracked-company"
            && edge.producer == "tracked-company"
            && edge.consumer == "fetch"
    }));
    assert!(graph.edges.iter().any(|edge| {
        edge.contract == "sec-filing" && edge.producer == "fetch" && edge.consumer == "sec-filing"
    }));
    assert_eq!(
        graph
            .nodes
            .iter()
            .filter(|node| node.kind == "blueprint")
            .count(),
        2
    );
    assert!(graph.nodes.iter().all(|node| node.kind != "component"));
}

/// Regression guard for the shared graph migration: the exact wire shape of
/// `Topology` (node order and kinds, detail payloads, edge order, resource
/// owner order) must keep matching what the original walker produced.
#[test]
fn topology_output_shape_is_unchanged_after_the_shared_graph_migration() {
    let source = r#"
component raw { version: 1.0.0
 schema: "valle:raw@1" }
component candidate { version: 1.0.0
 schema: "valle:candidate@1" }
component stable { version: 1.0.0
 schema: "valle:stable@1" }
system extract {
 version: 1.0.0
 uses: valle:extract@1.0.0
 match: {
     all: [raw]
 }
 reads: [raw]
 writes: [candidate]
}
system compile {
 version: 1.0.0
 uses: valle:compile@1.0.0
 match: {
     all: [candidate]
 }
 reads: [candidate]
 writes: [stable]
}
world demo {
 version: 1.0.0
 systems: [extract@1.0.0, compile@1.0.0]
}
"#;
    let manifest = valang::compile(source, CompileOptions::system(LanguageProfile::Valle)).unwrap();
    let graph = topology(&manifest, &manifest.worlds[0]).unwrap();

    // World node first, then per binding: the system, then its resources
    // on first encounter.
    assert_eq!(
        graph
            .nodes
            .iter()
            .map(|node| (node.id.as_str(), node.kind.as_str()))
            .collect::<Vec<_>>(),
        vec![
            ("demo", "world"),
            ("extract", "system"),
            ("raw", "component"),
            ("candidate", "component"),
            ("compile", "system"),
            ("stable", "component"),
        ]
    );

    // Detail payloads are still the full serialized manifest sections.
    assert_eq!(
        graph.nodes[0].detail,
        serde_json::to_value(&manifest.worlds[0]).unwrap()
    );
    let extract = manifest.systems.iter().find(|s| s.id == "extract").unwrap();
    assert_eq!(
        graph.nodes[1].detail,
        serde_json::to_value(extract).unwrap()
    );
    let raw = manifest.components.iter().find(|c| c.id == "raw").unwrap();
    assert_eq!(graph.nodes[2].detail, serde_json::to_value(raw).unwrap());

    // Edges stay sorted by (contract, producer, consumer) and deduplicated:
    // the `raw` read appears in both `match.all` and `reads` exactly once.
    assert_eq!(
        graph
            .edges
            .iter()
            .map(|e| (
                e.contract.as_str(),
                e.producer.as_str(),
                e.consumer.as_str()
            ))
            .collect::<Vec<_>>(),
        vec![
            ("candidate", "candidate", "compile"),
            ("candidate", "extract", "candidate"),
            ("raw", "raw", "extract"),
            ("stable", "compile", "stable"),
        ]
    );

    // Resource ownership stays in walk order: each write, by its writer.
    assert_eq!(
        graph
            .resources
            .iter()
            .map(|r| (
                r.resource.as_str(),
                r.owner_id.as_str(),
                r.owner_kind.as_str()
            ))
            .collect::<Vec<_>>(),
        vec![
            ("candidate", "extract", "system"),
            ("stable", "compile", "system"),
        ]
    );
}

#[test]
fn topology_reports_a_binding_with_no_declared_system() {
    let source = r#"
system real { version: 1.0.0
 uses: valle:real@1.0.0
 writes: [out]
}
world demo {
 version: 1.0.0
 systems: [real@1.0.0]
}
"#;
    let mut manifest =
        valang::compile(source, CompileOptions::system(LanguageProfile::Valle)).unwrap();
    // The compile-time validator normally rejects this; reach the runtime
    // check by injecting a dangling binding into an otherwise valid world.
    let world = &mut manifest.worlds[0];
    world.systems.push(valang::SystemBinding {
        system: "ghost".into(),
        version: "9.9.9".into(),
    });
    let world = &manifest.worlds[0];

    let error = topology(&manifest, world).expect_err("dangling binding must fail");
    let message = error.to_string();
    assert!(message.contains("ghost"), "unexpected error: {message}");
}

/// Regression (review finding): the shared graph keys resources by
/// their rendered reference id (VAPI's identity), so Valled must still
/// apply its own rule — a reference onto a locally declared component is
/// identified by the component's bare id, and references that collapse onto
/// one id share one node, one edge set, and one ownership row per write.
#[test]
fn topology_collapses_versioned_references_onto_bare_component_ids() {
    let source = r#"
component raw { version: 1.0.0
 schema: "valle:raw@1" }
system writer { version: 1.0.0
 uses: valle:writer@1.0.0
 writes: [raw@1.0.0]
}
system reader { version: 1.0.0
 uses: valle:reader@1.0.0
 reads: [raw]
}
world demo { version: 1.0.0
 systems: [writer@1.0.0, reader@1.0.0]
}
"#;
    let manifest = valang::compile(source, CompileOptions::system(LanguageProfile::Valle)).unwrap();
    let graph = topology(&manifest, &manifest.worlds[0]).unwrap();

    // `raw@1.0.0` (written) and `raw` (read) collapse onto one `raw` node,
    // fully typed as the declared component — no `raw@1.0.0` anywhere.
    assert!(
        graph.nodes.iter().all(|node| node.id != "raw@1.0.0"),
        "the versioned spelling must collapse away"
    );
    let raw_nodes: Vec<&str> = graph
        .nodes
        .iter()
        .filter(|node| node.id == "raw")
        .map(|node| node.kind.as_str())
        .collect();
    assert_eq!(raw_nodes, vec!["component"]);
    let raw = manifest.components.iter().find(|c| c.id == "raw").unwrap();
    assert_eq!(
        graph
            .nodes
            .iter()
            .find(|node| node.id == "raw")
            .unwrap()
            .detail,
        serde_json::to_value(raw).unwrap()
    );

    assert!(graph.edges.iter().any(|edge| {
        edge.contract == "raw" && edge.producer == "writer" && edge.consumer == "raw"
    }));
    assert!(graph.edges.iter().any(|edge| {
        edge.contract == "raw" && edge.producer == "raw" && edge.consumer == "reader"
    }));
    assert_eq!(
        graph
            .resources
            .iter()
            .map(|owner| (owner.resource.as_str(), owner.owner_id.as_str()))
            .collect::<Vec<_>>(),
        vec![("raw", "writer")]
    );
}

/// Regression (review finding): ids are per-kind namespaces in the shared
/// graph, so a system may share an id with a blueprint it reads — both
/// nodes appear in the topology, as they did before the shared graph extraction.
#[test]
fn topology_keeps_system_and_blueprint_nodes_that_share_an_id() {
    let source = r#"
system widget { version: 1.0.0
 uses: valle:widget@1.0.0
 reads: [widget]
 writes: [out]
}
world demo { version: 1.0.0
 systems: [widget@1.0.0]
}
"#;
    let manifest = valang::compile(source, CompileOptions::system(LanguageProfile::Valle)).unwrap();
    let graph = topology(&manifest, &manifest.worlds[0]).unwrap();

    let widget_kinds: Vec<&str> = graph
        .nodes
        .iter()
        .filter(|node| node.id == "widget")
        .map(|node| node.kind.as_str())
        .collect();
    assert_eq!(widget_kinds, vec!["system", "blueprint"]);
    assert!(graph.edges.iter().any(|edge| {
        edge.contract == "widget" && edge.producer == "widget" && edge.consumer == "widget"
    }));
}
