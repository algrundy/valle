use valang::{CompileOptions, LanguageProfile};
use valled::deploy::graph::topology;

#[test]
fn topology_connects_component_reads_and_writes() {
    let source = r#"
component raw { version: 1.0.0
 schema: valle:raw@1 }
component candidate { version: 1.0.0
 schema: valle:candidate@1 }
component stable { version: 1.0.0
 schema: valle:stable@1 }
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
 schema: valle:raw@1 }
component normalized { version: 1.0.0
 schema: valle:normalized@1 }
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
    assert!(
        graph
            .nodes
            .iter()
            .all(|node| node.kind != "component")
    );
}
