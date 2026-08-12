
use virgil_core::plans::InputTransport;
use virgild::deploy::{
    aux::{components, lane_plan, subsystem},
    container::ContainerSpec,
};
use virlang::{CompileOptions, LanguageProfile, ManifestDeclaration};

#[test]
fn lowers_a_lane_to_one_immutable_worker_plan() {
    let source = r#"
                component demo.component {
                implements: virgil:vact@1.0.0
                version: 1.0.0
                abi: virgil:vact@1.0.0
                accepts: [document.raw]
                emits: [fact.candidate]
                }
                subsystem demo {
                version: 1.0.0
                document_types: [budget]
                external_inputs: [document.raw]
                external_outputs: [fact.candidate]
                lanes: [extract]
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
                maximum_replicas: 4
                concurrency: 2
                ordering: unordered
                audit_subject: virgil.audit.demo.extract
                audit_failure: required
                }
                "#;
    let manifest =
        virlang::compile(source, CompileOptions::system(LanguageProfile::Virgil)).unwrap();
    let subsystem = subsystem(&manifest).unwrap();
    let components = components(&manifest);
    let lane = manifest
        .declarations
        .iter()
        .find_map(|value| match value {
            ManifestDeclaration::Lane(value) => Some(value.as_ref()),
            _ => None,
        })
        .unwrap();
    let plan = lane_plan(
        &subsystem.id,
        subsystem.plan.scope,
        lane,
        &components,
        "virgil.systems.demo.extract.jobs",
        "virgil.systems.demo.extract.results",
    )
    .unwrap();
    assert_eq!(plan.subsystem.pipeline.stages.len(), 1);
    assert_eq!(plan.worker.maximum_concurrency, 2);
    assert!(
        matches!(plan.subsystem.transport.input, InputTransport::Nats { ref subject, .. } if subject == "virgil.systems.demo.extract.jobs")
    );
}

#[test]
fn dummy_container_is_one_subsystem_intent_and_says_hello_world() {
    let spec = ContainerSpec::dummy("demo", "virgil/vworker:dev", vec!["plan.json".into()]);
    assert_eq!(spec.name, "virgil-demo");
    assert!(spec.command.join(" ").contains("hello world"));
    assert!(spec.dockerfile.contains("hello world"));
    assert_eq!(spec.worker_plan_keys, ["plan.json"]);
}
