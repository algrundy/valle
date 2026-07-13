use std::collections::BTreeSet;

use gumlang::{
    compile_frontend, Capability, ComponentKind, ComponentPlan, ProgramIr,
};

const FULL_PROGRAM: &str = include_str!("fixtures/valid/full_program.gum");

fn capabilities(values: impl IntoIterator<Item = Capability>) -> BTreeSet<Capability> {
    values.into_iter().collect()
}

fn component<'a>(program: &'a ProgramIr, name: &str) -> &'a gumlang::ComponentIr {
    program
        .components
        .iter()
        .find(|component| component.id.as_str() == name)
        .unwrap_or_else(|| panic!("missing component {name}"))
}

#[test]
fn every_block_lowers_to_exactly_one_component() {
    let program = compile_frontend(FULL_PROGRAM).expect("fixture must compile");

    assert_eq!(program.components.len(), 9);
    let names = program
        .components
        .iter()
        .map(|component| component.id.as_str())
        .collect::<Vec<_>>();

    assert_eq!(
        names,
        vec![
            "sec.reported_measurement",
            "sec.usd_measurements",
            "sec.largest_measurements",
            "sec.related_documents",
            "sec.period_change",
            "sec.notify_failure",
            "sec.pipeline",
            "predicates",
            "sec.capture",
        ]
    );
}

#[test]
fn component_authority_is_derived_from_block_kind() {
    let program = compile_frontend(FULL_PROGRAM).expect("fixture must compile");

    let cases = [
        ("sec.reported_measurement", ComponentKind::Fact, capabilities([Capability::ComposeFacts])),
        ("sec.usd_measurements", ComponentKind::View, capabilities([Capability::ManageViews])),
        ("sec.largest_measurements", ComponentKind::Query, capabilities([Capability::QueryStructuredData])),
        ("sec.related_documents", ComponentKind::Search, capabilities([Capability::SearchDocuments])),
        ("sec.period_change", ComponentKind::Compare, capabilities([Capability::QueryStructuredData])),
        ("sec.notify_failure", ComponentKind::Action, capabilities([Capability::RunExternalAction])),
        ("sec.pipeline", ComponentKind::Gumline, capabilities([Capability::ResolveComponents])),
        ("predicates", ComponentKind::Symbols, capabilities([])),
        ("sec.capture", ComponentKind::Flow, capabilities([Capability::RunBrowserFlow])),
    ];

    for (name, kind, expected_capabilities) in cases {
        let component = component(&program, name);
        assert_eq!(component.kind, kind, "wrong kind for {name}");
        assert_eq!(component.capabilities, expected_capabilities, "wrong capabilities for {name}");
    }
}

#[test]
fn typed_and_untyped_plans_are_not_conflated() {
    let program = compile_frontend(FULL_PROGRAM).expect("fixture must compile");

    assert!(matches!(
        component(&program, "sec.capture").plan,
        ComponentPlan::Flow(_)
    ));

    for name in [
        "sec.reported_measurement",
        "sec.usd_measurements",
        "sec.largest_measurements",
        "sec.related_documents",
        "sec.period_change",
        "sec.notify_failure",
        "sec.pipeline",
        "predicates",
    ] {
        assert!(
            matches!(component(&program, name).plan, ComponentPlan::Pending(_)),
            "{name} must remain pending until its dedicated block compiler exists"
        );
    }
}

#[test]
fn a_flow_component_contains_a_plan_not_runtime_handles() {
    let program = compile_frontend(FULL_PROGRAM).expect("fixture must compile");
    let ComponentPlan::Flow(plan) = &component(&program, "sec.capture").plan else {
        panic!("capture should have a typed flow plan");
    };

    // This is the key WASM boundary: the guest contains declarative data that
    // a host capability can execute. It does not contain a browser, socket,
    // filesystem handle, credential, or long-lived worker.
    assert_eq!(plan.flow.name, "sec.capture");
    assert_eq!(plan.flow.steps.len(), 2);
    assert_eq!(plan.flow.steps[0].name, "open_page");
    assert_eq!(plan.flow.steps[1].name, "open_profiles");
}
