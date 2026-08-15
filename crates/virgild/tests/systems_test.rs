use virgild::deploy::graph::topology;
use virlang::{CompileOptions, LanguageProfile};

#[test]
fn topology_connects_contract_producers_to_consumers() {
    let source = r#"
component extract {
    type: worker
    implements: virgil:vact@1.0.0
    version: 1.0.0
    accepts: [document.raw]
    emits: [fact.candidate]
}

component compile {
    type: fact
    implements: virgil:vact@1.0.0
    version: 1.0.0
    accepts: [fact.candidate]
    emits: [fact.stable]
    reads: [candidates, facts]
    writes: [facts]
}
subsystem demo {
    version: 1.0.0
    document_types: [budget]
    external_inputs: [document.raw]
    external_outputs: [fact.stable]
    components: [workers/extract@1.0.0, facts/compile@1.0.0]
    scope: tenant
}
                            "#;
    let manifest =
        virlang::compile(source, CompileOptions::system(LanguageProfile::Virgil)).unwrap();
    let graph = topology(&manifest, &manifest.subsystems[0]).unwrap();
    assert!(
        graph
            .edges
            .iter()
            .any(|edge| edge.contract == "fact.candidate"
                && edge.producer == "extract"
                && edge.consumer == "compile")
    );
    assert!(graph.edges.iter().any(|edge| {
        edge.contract == "document.raw"
            && edge.producer == "input:document.raw"
            && edge.consumer == "extract"
    }));
    assert!(graph.edges.iter().any(|edge| {
        edge.contract == "fact.stable"
            && edge.producer == "compile"
            && edge.consumer == "output:fact.stable"
    }));
    assert_eq!(
        graph
            .nodes
            .iter()
            .filter(|node| node.kind == "worker" || node.kind == "fact")
            .count(),
        2
    );
}

#[test]
fn topology_is_scoped_per_subsystem() {
    let source = r#"
component shared {
    type: worker
    implements: virgil:vact@1.0.0
    version: 1.0.0
    accepts: [document.raw]
    emits: [document.normalized]
}
subsystem alpha {
    version: 1.0.0
    external_inputs: [document.raw]
    external_outputs: [document.normalized]
    components: [workers/shared@1.0.0]
}
subsystem beta {
    version: 1.0.0
    external_inputs: [document.raw]
    components: [workers/shared@1.0.0]
}
"#;
    let manifest =
        virlang::compile(source, CompileOptions::system(LanguageProfile::Virgil)).unwrap();
    let alpha = topology(&manifest, &manifest.subsystems[0]).unwrap();
    let beta = topology(&manifest, &manifest.subsystems[1]).unwrap();

    assert!(alpha.nodes.iter().any(|node| node.id == "alpha"));
    assert!(!alpha.nodes.iter().any(|node| node.id == "beta"));
    assert!(beta.nodes.iter().any(|node| node.id == "beta"));
    assert!(!beta.nodes.iter().any(|node| node.id == "alpha"));
    assert!(alpha.nodes.iter().any(|node| node.id == "shared"));
    assert!(beta.nodes.iter().any(|node| node.id == "shared"));
}
