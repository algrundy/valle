use valang::{
    CompileOptions, ComponentQueryManifest, FrontendQueryContract, LanguageProfile, QueryOperator,
    QueryOrder, QueryPredicate, SortDirection, compile,
};

const SYSTEM: &str = include_str!("../examples/municipal-finance.vir");

#[test]
fn ecs_manifest_compiles_deterministically() {
    let options = CompileOptions::system(LanguageProfile::Valle);
    let first = compile(SYSTEM, options).unwrap();
    let second = compile(SYSTEM, options).unwrap();
    assert_eq!(first, second);
    assert_eq!(first.schema_version, 3);
    assert_eq!(first.components.len(), 4);
    assert_eq!(first.systems.len(), 3);
    assert_eq!(first.worlds.len(), 1);
    assert!(first.manifest_digest.starts_with("blake3:"));
}

#[test]
fn components_are_data_and_systems_hold_behavior() {
    let manifest = compile(SYSTEM, CompileOptions::system(LanguageProfile::Valle)).unwrap();
    let component = manifest
        .components
        .iter()
        .find(|component| component.id == "municipal-fact")
        .unwrap();
    assert_eq!(component.schema, "valle:municipal-fact@1");
    let system = manifest
        .systems
        .iter()
        .find(|system| system.id == "compile-municipal-facts")
        .unwrap();
    assert_eq!(system.query.all, ["fact-candidate"]);
    assert_eq!(system.writes, ["municipal-fact"]);
}

#[test]
fn rejects_system_access_to_unknown_components() {
    let source = SYSTEM.replace("reads: [fact-candidate]", "reads: [missing]");
    assert!(compile(&source, CompileOptions::system(LanguageProfile::Valle)).is_err());
}

#[test]
fn world_binds_versioned_systems() {
    let source = SYSTEM.replace("extract-budget@1.4.0", "extract-budget@9.0.0");
    assert!(compile(&source, CompileOptions::system(LanguageProfile::Valle)).is_err());
}

#[test]
fn frontend_contract_morphs_to_valang_without_exposing_an_ast() {
    let contract = FrontendQueryContract {
        id: "moving-trams".into(),
        world: "municipal-finance".into(),
        components: ComponentQueryManifest {
            all: vec!["municipal-fact".into()],
            ..Default::default()
        },
        predicates: vec![QueryPredicate {
            component: "municipal-fact".into(),
            field: "amount".into(),
            operator: QueryOperator::GreaterOrEqual,
            value: "1000000".into(),
        }],
        select: vec!["tram.id".into(), "municipal-fact.amount".into()],
        order_by: vec![QueryOrder {
            field: "municipal-fact.amount".into(),
            direction: SortDirection::Descending,
        }],
        limit: 25,
    };
    let source = contract.to_valang();
    assert!(source.starts_with("query moving-trams"));
    let query = contract.compile().unwrap();
    assert_eq!(query.world, "municipal-finance");
    assert_eq!(query.predicates[0].operator, QueryOperator::GreaterOrEqual);
    assert_eq!(query.limit, 25);
}

#[test]
fn manifests_round_trip() {
    let manifest = compile(SYSTEM, CompileOptions::system(LanguageProfile::Valle)).unwrap();
    let bytes = serde_json::to_vec(&manifest).unwrap();
    assert_eq!(manifest, serde_json::from_slice(&bytes).unwrap());
}
