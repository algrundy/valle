use virlang::{CompileOptions, ComponentType, LanguageProfile, compile};
const SYSTEM: &str = include_str!("../examples/municipal-finance.vir");

#[test]
fn compiles_deterministically() {
    let o = CompileOptions::system(LanguageProfile::Virgil);
    let a = compile(SYSTEM, o).unwrap();
    let b = compile(SYSTEM, o).unwrap();
    assert_eq!(a, b);
    assert_eq!(a.components.len(), 4);
    assert_eq!(a.subsystems.len(), 1);
    assert!(a.manifest_digest.starts_with("blake3:"));
}
#[test]
fn facts_are_components() {
    let m = compile(SYSTEM, CompileOptions::system(LanguageProfile::Virgil)).unwrap();
    let f = m
        .components
        .iter()
        .find(|c| c.component_type == ComponentType::Fact)
        .unwrap();
    assert_eq!(f.id, "compile-municipal-facts");
    assert_eq!(f.reads, ["extracted-records", "facts"]);
}
#[test]
fn rejects_old_top_level_nouns() {
    for kind in ["fact", "lane", "authority", "projector"] {
        let s = format!("{kind} stray {{ version: 1.0.0 }}");
        assert!(compile(&s, CompileOptions::system(LanguageProfile::Virgil)).is_err());
    }
}
#[test]
fn enforces_typed_folders() {
    let s = SYSTEM.replace(
        "facts/compile-municipal-facts",
        "workers/compile-municipal-facts",
    );
    assert!(compile(&s, CompileOptions::system(LanguageProfile::Virgil)).is_err());
}
#[test]
fn fact_contract_is_explicit() {
    let s = SYSTEM.replace("    writes: [facts]\n", "");
    assert!(compile(&s, CompileOptions::system(LanguageProfile::Virgil)).is_err());
}
#[test]
fn manifests_round_trip() {
    let m = compile(SYSTEM, CompileOptions::system(LanguageProfile::Virgil)).unwrap();
    let bytes = serde_json::to_vec(&m).unwrap();
    assert_eq!(m, serde_json::from_slice(&bytes).unwrap());
}
