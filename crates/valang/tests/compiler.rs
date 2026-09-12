//! Acceptance tests for the current schema: the two real example files
//! from the design direction — a system-plane world (`newageb.val`) and a
//! client-plane request file (`client-valang.val`) — must compile
//! successfully and deterministically into typed manifests.

use std::collections::BTreeMap;

use valang::{
    AuthorPlane, BlueprintRef, CompileOptions, ComponentQueryManifest, ConfigValue, FactAction,
    LanguageProfile, QueryOperator, RuntimeLane, Scope, SortDirection, compile,
};

const SYSTEM_PLANE: &str = include_str!("../examples/newageb.val");
const CLIENT_PLANE: &str = include_str!("../examples/client-valang.val");

#[test]
fn system_plane_example_compiles_deterministically() {
    let options = CompileOptions::system(LanguageProfile::Valle);
    let first = compile(SYSTEM_PLANE, options).unwrap();
    let second = compile(SYSTEM_PLANE, options).unwrap();
    assert_eq!(first, second);
    assert_eq!(first.schema_version, 6);
    assert_eq!(first.author_plane, AuthorPlane::System);
    assert!(first.components.is_empty());
    assert_eq!(first.systems.len(), 4);
    assert_eq!(first.worlds.len(), 1);
    assert!(first.queries.is_empty());
    assert!(first.searches.is_empty());
    assert!(first.fact_mutations.is_empty());
    assert!(first.manifest_digest.starts_with("blake3:"));
}

#[test]
fn executable_installations_default_to_the_system_lane() {
    let manifest = compile(SYSTEM_PLANE, CompileOptions::system(LanguageProfile::Valle)).unwrap();
    assert!(
        manifest
            .systems
            .iter()
            .all(|system| system.runtime_lane == RuntimeLane::System)
    );
}

#[test]
fn service_lane_is_typed_and_invalid_lanes_are_compile_errors() {
    let service = r#"
system fact-store {
    version: 1.0.0
    uses: virgil:fact-store@1.0.0
    lane: service
    reads: [facts]
}
"#;
    let manifest = compile(service, CompileOptions::system(LanguageProfile::Valle)).unwrap();
    assert_eq!(manifest.systems[0].runtime_lane, RuntimeLane::Service);

    let invalid = service.replace("lane: service", "lane: daemon");
    let error = compile(&invalid, CompileOptions::system(LanguageProfile::Valle))
        .expect_err("an unknown lane must not panic or compile");
    assert!(error.message.contains("unsupported runtime lane `daemon`"));
}

#[test]
fn schema_v4_manifests_default_existing_installations_to_systems() {
    let manifest = compile(SYSTEM_PLANE, CompileOptions::system(LanguageProfile::Valle)).unwrap();
    let mut encoded = serde_json::to_value(manifest).unwrap();
    encoded["schema_version"] = 4.into();
    for system in encoded["systems"].as_array_mut().unwrap() {
        system.as_object_mut().unwrap().remove("runtime_lane");
    }

    let restored: valang::ValangManifest = serde_json::from_value(encoded).unwrap();
    assert_eq!(restored.schema_version, 4);
    assert!(
        restored
            .systems
            .iter()
            .all(|system| system.runtime_lane == RuntimeLane::System)
    );
}

#[test]
fn system_plane_example_installs_a_signed_component_with_full_configuration() {
    let manifest = compile(SYSTEM_PLANE, CompileOptions::system(LanguageProfile::Valle)).unwrap();

    let fetch = manifest
        .systems
        .iter()
        .find(|system| system.id == "fetch-10k-filings")
        .expect("fetch-10k-filings is declared");
    assert_eq!(fetch.version, "1.0.0");
    assert_eq!(
        fetch.uses,
        BlueprintRef::versioned("virgil:sec-edgar-target", "1.0.0")
    );
    assert_eq!(fetch.role.as_deref(), Some("target"));
    assert_eq!(
        fetch.on,
        vec!["tracked-company.changed", "refresh-10k.requested"]
    );
    assert_eq!(
        fetch.r#match,
        ComponentQueryManifest {
            all: vec!["tracked-company".into()],
            none: vec!["fetch-disabled".into()],
            ..Default::default()
        }
    );
    assert_eq!(
        fetch.reads,
        vec![
            BlueprintRef::unversioned("tracked-company"),
            BlueprintRef::unversioned("refresh-10k"),
        ]
    );
    assert_eq!(
        fetch.writes,
        vec![
            BlueprintRef::unversioned("sec-filing"),
            BlueprintRef::unversioned("fetch-status"),
        ]
    );
    assert_eq!(fetch.run_on, "network");
    assert_eq!(
        fetch.bind.get("targets"),
        Some(&BlueprintRef::unversioned("tracked-company"))
    );
    assert_eq!(
        fetch.bind.get("documents"),
        Some(&BlueprintRef::unversioned("sec-filing"))
    );
    assert_eq!(
        fetch.with.get("forms"),
        Some(&ConfigValue::List(vec![
            ConfigValue::Text("10-K".into()),
            ConfigValue::Text("10-K/A".into()),
        ]))
    );
    assert!(fetch.rules.is_empty());
}

#[test]
fn system_plane_example_preserves_fact_compiler_rules_verbatim() {
    let manifest = compile(SYSTEM_PLANE, CompileOptions::system(LanguageProfile::Valle)).unwrap();

    let compiler = manifest
        .systems
        .iter()
        .find(|system| system.id == "compile-annual-revenue")
        .expect("compile-annual-revenue is declared");
    assert_eq!(
        compiler.uses,
        BlueprintRef::versioned("virgil:fact-compiler", "1.0.0")
    );
    assert_eq!(
        compiler.writes,
        vec![BlueprintRef::versioned("annual-revenue", "1.0.0")]
    );
    assert_eq!(compiler.run_on, "facts");
    assert_eq!(
        compiler.bind.get("facts"),
        Some(&BlueprintRef::versioned("annual-revenue", "1.0.0"))
    );

    // `accept-when` is a restricted rule expression this compiler does not
    // interpret — it must survive lowering byte-for-byte, quotes included.
    assert_eq!(
        compiler.rules.get("accept-when"),
        Some(&ConfigValue::Text(
            "candidate.concept == \"us-gaap:Revenues\"".into()
        ))
    );
    assert_eq!(
        compiler.rules.get("identity"),
        Some(&ConfigValue::List(vec![
            ConfigValue::Text("candidate.company-cik".into()),
            ConfigValue::Text("candidate.fiscal-year".into()),
        ]))
    );
    assert_eq!(
        compiler.rules.get("amount-usd"),
        Some(&ConfigValue::Text("candidate.value".into()))
    );
}

#[test]
fn system_plane_example_world_binds_its_versioned_systems_and_facts() {
    let manifest = compile(SYSTEM_PLANE, CompileOptions::system(LanguageProfile::Valle)).unwrap();

    let world = &manifest.worlds[0];
    assert_eq!(world.id, "sec-research");
    assert_eq!(world.scope, Scope::Tenant);
    assert_eq!(
        world.facts,
        vec![BlueprintRef::versioned("annual-revenue", "1.0.0")]
    );
    assert_eq!(
        world
            .systems
            .iter()
            .map(|binding| binding.system.as_str())
            .collect::<Vec<_>>(),
        vec![
            "fetch-10k-filings",
            "extract-10k",
            "compile-annual-revenue",
            "index-10k",
        ]
    );
    assert!(
        world
            .systems
            .iter()
            .all(|binding| binding.version == "1.0.0")
    );
}

#[test]
fn world_rejects_a_system_binding_at_the_wrong_version() {
    let source = SYSTEM_PLANE.replace("fetch-10k-filings@1.0.0,", "fetch-10k-filings@9.9.9,");
    assert!(compile(&source, CompileOptions::system(LanguageProfile::Valle)).is_err());
}

#[test]
fn system_declarations_are_rejected_on_the_client_plane() {
    assert!(compile(SYSTEM_PLANE, CompileOptions::client(LanguageProfile::Valle)).is_err());
}

#[test]
fn client_plane_example_compiles_deterministically() {
    let options = CompileOptions::client(LanguageProfile::Valle);
    let first = compile(CLIENT_PLANE, options).unwrap();
    let second = compile(CLIENT_PLANE, options).unwrap();
    assert_eq!(first, second);
    assert_eq!(first.schema_version, 6);
    assert_eq!(first.author_plane, AuthorPlane::Client);
    assert_eq!(first.queries.len(), 1);
    assert_eq!(first.searches.len(), 1);
    assert_eq!(first.fact_mutations.len(), 1);
}

#[test]
fn client_plane_example_query_targets_and_orders_facts() {
    let manifest = compile(CLIENT_PLANE, CompileOptions::client(LanguageProfile::Valle)).unwrap();

    let query = &manifest.queries[0];
    assert_eq!(query.id, "largest-revenues");
    assert_eq!(query.world, "sec-research");
    assert_eq!(
        query.targets,
        vec![BlueprintRef::versioned("annual-revenue", "1.0.0")]
    );
    assert_eq!(query.predicates.len(), 1);
    assert_eq!(query.predicates[0].component, "annual-revenue");
    assert_eq!(query.predicates[0].field, "amount-usd");
    assert_eq!(query.predicates[0].operator, QueryOperator::GreaterOrEqual);
    assert_eq!(query.predicates[0].value, "1000000000");
    assert_eq!(
        query.select,
        vec![
            "annual-revenue.company-cik",
            "annual-revenue.fiscal-year",
            "annual-revenue.amount-usd",
        ]
    );
    assert_eq!(query.order_by[0].field, "annual-revenue.amount-usd");
    assert_eq!(query.order_by[0].direction, SortDirection::Descending);
    assert_eq!(query.limit, 25);
}

#[test]
fn client_plane_example_search_filters_by_bare_field() {
    let manifest = compile(CLIENT_PLANE, CompileOptions::client(LanguageProfile::Valle)).unwrap();

    let search = &manifest.searches[0];
    assert_eq!(search.id, "risk-factors");
    assert_eq!(search.world, "sec-research");
    assert_eq!(search.index, "filings-search-index");
    assert_eq!(search.text, "supply chain disruption");
    assert_eq!(search.filters.len(), 1);
    // `form|eq|10-K` names no component, so `parse_predicate` leaves it
    // empty rather than misparsing the operator as the field.
    assert_eq!(search.filters[0].component, "");
    assert_eq!(search.filters[0].field, "form");
    assert_eq!(search.filters[0].operator, QueryOperator::Eq);
    assert_eq!(search.filters[0].value, "10-K");
    assert_eq!(search.limit, 25);
}

#[test]
fn client_plane_example_supersedes_a_fact_with_evidence() {
    let manifest = compile(CLIENT_PLANE, CompileOptions::client(LanguageProfile::Valle)).unwrap();

    let mutation = &manifest.fact_mutations[0];
    assert_eq!(mutation.id, "correct-annual-revenue");
    assert_eq!(mutation.world, "sec-research");
    assert_eq!(mutation.action, FactAction::Supersede);
    assert_eq!(
        mutation.fact,
        BlueprintRef::versioned("annual-revenue", "1.0.0")
    );

    let mut identity = BTreeMap::new();
    identity.insert(
        "company-cik".to_string(),
        ConfigValue::Text("0000320193".into()),
    );
    identity.insert("fiscal-year".to_string(), ConfigValue::Int(2025));
    assert_eq!(mutation.identity, identity);

    let mut values = BTreeMap::new();
    values.insert("amount-usd".to_string(), ConfigValue::Int(416_161_000_000));
    values.insert(
        "filing-accession".to_string(),
        ConfigValue::Text("user-correction".into()),
    );
    assert_eq!(mutation.values, values);

    assert_eq!(mutation.evidence.as_deref(), Some("user:document/83af..."));
    assert_eq!(
        mutation.reason.as_deref(),
        Some("Corrected against the audited filing")
    );
}

#[test]
fn fact_mutation_requires_evidence() {
    let source = CLIENT_PLANE.replace("evidence: user:document/83af...\n", "");
    assert!(compile(&source, CompileOptions::client(LanguageProfile::Valle)).is_err());
}

#[test]
fn manifests_round_trip_through_json() {
    let system_manifest =
        compile(SYSTEM_PLANE, CompileOptions::system(LanguageProfile::Valle)).unwrap();
    let bytes = serde_json::to_vec(&system_manifest).unwrap();
    assert_eq!(system_manifest, serde_json::from_slice(&bytes).unwrap());

    let client_manifest =
        compile(CLIENT_PLANE, CompileOptions::client(LanguageProfile::Valle)).unwrap();
    let bytes = serde_json::to_vec(&client_manifest).unwrap();
    assert_eq!(client_manifest, serde_json::from_slice(&bytes).unwrap());
}
