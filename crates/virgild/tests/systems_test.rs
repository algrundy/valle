use virgild::deploy::graph::topology;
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
            .filter(|node| node.kind == "lane")
            .count(),
        2
    );
}
