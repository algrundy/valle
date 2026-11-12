//! Acceptance tests for the current schema: the two real example files
//! from the design direction — a system-plane world (`newageb.val`) and a
//! client-plane request file (`client-valang.val`) — must compile
//! successfully and deterministically into typed manifests.

use std::collections::BTreeMap;

use valang::{
    AuthorPlane, BlueprintRef, CompileOptions, ComponentQueryManifest, ConfigValue, FactAction,
    LanguageProfile, QueryOperator, RouteDelivery, RouteManifest, RuntimeLane, Scope,
    SortDirection, compile,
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

// ---------------------------------------------------------------------
// world routes
// ---------------------------------------------------------------------

const ROUTED_WORLD: &str = r#"
system target {
    version: 1.0.0
    uses: valle:target@1.0.0
    reads: [discovered-target]
    writes: [document]
    run-on: network
}
system extractor {
    version: 1.0.0
    uses: valle:extractor@1.0.0
    reads: [document]
    writes: [discovered-target]
    run-on: documents
}
world demo {
    version: 1.0.0
    systems: [target@1.0.0, extractor@1.0.0]
    routes: [
        {id: target-to-extractor, from: target, to: extractor, contract: document, delivery: direct},
        {id: extractor-to-target, from: extractor, to: target, contract: discovered-target, delivery: dedupe}
    ]
}
"#;

fn routed_world_with(routes: &str) -> String {
    let start = ROUTED_WORLD.find("    routes: [").unwrap();
    let end = ROUTED_WORLD[start..].find("]\n").unwrap() + start + 2;
    format!(
        "{}{routes}\n{}",
        &ROUTED_WORLD[..start],
        &ROUTED_WORLD[end..]
    )
}

#[test]
fn world_routes_lower_into_typed_declarations() {
    let manifest = compile(ROUTED_WORLD, CompileOptions::system(LanguageProfile::Valle)).unwrap();
    let world = &manifest.worlds[0];

    assert_eq!(
        world.routes,
        vec![
            RouteManifest {
                id: "target-to-extractor".into(),
                from: "target".into(),
                to: "extractor".into(),
                contract: BlueprintRef::unversioned("document"),
                delivery: RouteDelivery::Direct,
                transform: None,
            },
            RouteManifest {
                id: "extractor-to-target".into(),
                from: "extractor".into(),
                to: "target".into(),
                contract: BlueprintRef::unversioned("discovered-target"),
                delivery: RouteDelivery::Dedupe,
                transform: None,
            },
        ]
    );
    // A route is dispatch authority, not component configuration.
    assert!(!world.configuration.contains_key("routes"));
}

#[test]
fn world_routes_default_to_direct_delivery() {
    let source = routed_world_with(
        "    routes: [{id: a-to-b, from: target, to: extractor, contract: document}]",
    );
    let manifest = compile(&source, CompileOptions::system(LanguageProfile::Valle)).unwrap();
    assert_eq!(manifest.worlds[0].routes[0].delivery, RouteDelivery::Direct);
}

#[test]
fn a_route_cannot_declare_its_own_subject() {
    let source = routed_world_with(
        "    routes: [{id: a-to-b, from: target, to: extractor, contract: document, subject: valle.anything}]",
    );
    let error = compile(&source, CompileOptions::system(LanguageProfile::Valle)).unwrap_err();
    assert!(error.to_string().contains("subject"), "{error}");
}

#[test]
fn malformed_routes_are_rejected() {
    for routes in [
        // not a list of objects
        "    routes: [target-to-extractor]",
        // missing a required field
        "    routes: [{id: a-to-b, from: target, contract: document}]",
        // unsupported delivery mode
        "    routes: [{id: a-to-b, from: target, to: extractor, contract: document, delivery: eventually}]",
        // unknown field
        "    routes: [{id: a-to-b, from: target, to: extractor, contract: document, retries: 3}]",
    ] {
        let source = routed_world_with(routes);
        assert!(
            compile(&source, CompileOptions::system(LanguageProfile::Valle)).is_err(),
            "expected `{routes}` to be rejected"
        );
    }
}

#[test]
fn a_world_without_routes_keeps_its_pre_route_digest() {
    // Pinned on purpose: adding the optional `routes` field must not
    // re-digest worlds that declare none.
    let source = "world demo {\n    version: 1.0.0\n}\n";
    let manifest = compile(source, CompileOptions::system(LanguageProfile::Valle)).unwrap();
    assert!(manifest.worlds[0].routes.is_empty());
    assert_eq!(
        manifest.worlds[0].digest,
        "blake3:6f23b814b4ffbd342adc7472c91325a15e9c39c7a29bfe2d0da00c3738257640",
        "world digest changed for a world that declares no routes"
    );
    assert_eq!(
        manifest.manifest_digest,
        "blake3:30c362426f7353bb204ccc49a2036675ad0f0a4d7489b1a3f5c52595a1f1980c",
        "manifest digest changed for a world that declares no routes"
    );
}

#[test]
fn changing_a_route_changes_the_world_digest() {
    let baseline = compile(ROUTED_WORLD, CompileOptions::system(LanguageProfile::Valle)).unwrap();
    let altered = compile(
        &ROUTED_WORLD.replace("delivery: dedupe", "delivery: direct"),
        CompileOptions::system(LanguageProfile::Valle),
    )
    .unwrap();
    assert_ne!(baseline.worlds[0].digest, altered.worlds[0].digest);
    assert_ne!(baseline.manifest_digest, altered.manifest_digest);
}

fn system(source: &str) -> valang::ValangManifest {
    compile(source, CompileOptions::system(LanguageProfile::Valle)).unwrap()
}

#[test]
fn decimal_configuration_is_numeric_and_versions_stay_text() {
    let manifest = system(
        r#"
system analyze {
    version: 1.0.0
    uses: vact.rf-analyze@0.1.0
    reads: [rf.capture.v1]
    with: {
        minimum_snr_db: 12.5
        offset: -0.25
        whole: 3.0
        fft_size: 2048
        release: 0.2.0
        quoted: "12.5"
        bands: [88.5, 108, 0.125]
    }
}
"#,
    );
    let with = &manifest.systems[0].with;
    let float = |value: f64| ConfigValue::Float(valang::FiniteF64::new(value).unwrap());
    assert_eq!(with["minimum_snr_db"], float(12.5));
    assert_eq!(with["offset"], float(-0.25));
    assert_eq!(with["whole"], float(3.0));
    assert_eq!(with["fft_size"], ConfigValue::Int(2048));
    assert_eq!(with["release"], ConfigValue::Text("0.2.0".into()));
    assert_eq!(with["quoted"], ConfigValue::Text("12.5".into()));
    assert_eq!(
        with["bands"],
        ConfigValue::List(vec![float(88.5), ConfigValue::Int(108), float(0.125)])
    );

    // JSON keeps the numeric type: an integer token stays `Int`, a decimal
    // comes back as the same `Float`.
    let json = serde_json::to_value(with).unwrap();
    assert_eq!(json["minimum_snr_db"], serde_json::json!(12.5));
    assert_eq!(json["whole"], serde_json::json!(3.0));
    let back: BTreeMap<String, ConfigValue> = serde_json::from_value(json).unwrap();
    assert_eq!(&back, with);
}

#[test]
fn finite_decimals_have_total_equality_and_round_trip_through_source() {
    assert!(valang::FiniteF64::new(f64::NAN).is_none());
    assert!(valang::FiniteF64::new(f64::INFINITY).is_none());
    assert_eq!(
        valang::FiniteF64::new(-0.0).unwrap(),
        valang::FiniteF64::new(0.0).unwrap()
    );
    for value in [12.5, -0.000001, 1.0e15 + 0.5, 0.1, 3.0, 5_800_000_000.25] {
        let finite = valang::FiniteF64::new(value).unwrap();
        let source = format!(
            "system s {{\n    version: 1.0.0\n    uses: a@1.0.0\n    with: {{ value: {} }}\n}}\n",
            finite.to_source()
        );
        assert_eq!(
            system(&source).systems[0].with["value"],
            ConfigValue::Float(finite),
            "{value} did not survive as {}",
            finite.to_source()
        );
    }
}

#[test]
fn existing_example_digests_are_unchanged_by_decimal_support() {
    // Pinned against the compiler before `float` existed.
    for (source, digest) in [
        (
            include_str!("../examples/newageb.val"),
            "blake3:fce75551ca8fc1933b88701646ee8f04b27640733989908a4267933d68d5d741",
        ),
        (
            include_str!("../../valled/examples/ch-robinson/ch-robinson.val"),
            "blake3:f3243dab9bd4bb8a82d090051ee797d6ba99f742eddf04a12f6a17e53f29b7e5",
        ),
        (
            include_str!("../../valled/examples/local-csv.val"),
            "blake3:f271dcc77baf3a198d1006e187d08335bf00c5c1b388a7696c22df147c98c5e2",
        ),
    ] {
        assert_eq!(system(source).manifest_digest, digest);
    }
}
