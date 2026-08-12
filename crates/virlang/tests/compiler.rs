use virlang::{
    compiler::{AuthorPlane, CompileOptions, LanguageProfile, compile},
    manifest::{Capability, DeclarationKind},
};

const SYSTEM: &str = r#"
source sec.edgar {
    class: regulatory
    jurisdiction: US
    trust: authoritative
}
component sec.fetch {
    implements: acquire.document
    emits: [document.sec.filing]
}
flow sec.filings {
    source: sec.edgar
    component: sec.fetch
    document_type: document.sec.filing
    depends_on: [sec.edgar, sec.fetch]
    schedule: daily
}
extract sec.def14a {
    accepts: document.sec.def14a
    formats: [html, pdf]
    decoder: document.html
    analyzers: [sec.proxy.executives, sec.proxy.compensation]
    emits: [candidate.executive_role, candidate.compensation]
    require_document: true
    require_location: true
    preserve_coordinates: true
}
fact sec.executive_compensation {
    from: candidate.compensation
    predicate: financial.executive_compensation@1
    subject_type: organization
    subject_key: candidate.cik
    value: candidate.amount
    unit: candidate.currency
    value_type: money
    period_start: candidate.period_start
    period_end: candidate.period_end
    filed_at: candidate.filed_at
    observed_at: candidate.observed_at
    evidence_document: candidate.document
    evidence_location: candidate.location
    evidence_fields: [candidate.amount, candidate.currency]
    revision: 2
}
projection sec.compensation_history {
    from: sec.executive_compensation
    dimensions: [subject, period_end]
    measures: [value:sum]
}
"#;

#[test]
fn system_source_compiles_to_deterministic_manifest() -> Result<(), Box<dyn std::error::Error>> {
    let options = CompileOptions::system(LanguageProfile::Virgil);
    let first = compile(SYSTEM, options)?;
    let second = compile(SYSTEM, options)?;
    assert_eq!(first, second);
    assert_eq!(first.declarations.len(), 6);
    assert!(first.source_digest.starts_with("blake3:"));
    assert!(first.manifest_digest.starts_with("blake3:"));
    Ok(())
}

#[test]
fn emitted_manifest_is_serializable() -> Result<(), Box<dyn std::error::Error>> {
    let manifest = compile(SYSTEM, CompileOptions::system(LanguageProfile::Virgil))?;
    let decoded = serde_json::from_slice(&serde_json::to_vec(&manifest)?)?;
    assert_eq!(manifest, decoded);
    Ok(())
}

#[test]
fn capabilities_are_derived_not_authored() -> Result<(), Box<dyn std::error::Error>> {
    let manifest = compile(SYSTEM, CompileOptions::system(LanguageProfile::Virgil))?;
    for capability in [
        Capability::AcquireDocument,
        Capability::ExtractCandidates,
        Capability::ComposeFacts,
        Capability::ManageProjections,
    ] {
        assert!(manifest.required_capabilities.contains(&capability));
    }
    Ok(())
}

#[test]
fn fact_contract_contains_temporal_predicate_and_evidence_mappings()
-> Result<(), Box<dyn std::error::Error>> {
    let manifest = compile(SYSTEM, CompileOptions::system(LanguageProfile::Virgil))?;
    let declaration = manifest
        .declarations
        .iter()
        .find(|value| value.id() == "sec.executive_compensation")
        .ok_or("missing fact")?;
    assert_eq!(declaration.kind, DeclarationKind::Fact);
    assert_eq!(declaration.revision, 2);
    assert_eq!(
        declaration.text("predicate"),
        Some("financial.executive_compensation@1")
    );
    assert!(declaration.text("period_start").is_some());
    assert!(declaration.text("period_end").is_some());
    assert_eq!(declaration.list("evidence_fields").map(<[_]>::len), Some(2));
    Ok(())
}

#[test]
fn extraction_contract_is_typed() -> Result<(), Box<dyn std::error::Error>> {
    let manifest = compile(SYSTEM, CompileOptions::system(LanguageProfile::Virgil))?;
    let declaration = manifest
        .declarations
        .iter()
        .find(|value| value.id() == "sec.def14a")
        .ok_or("missing extract")?;
    assert_eq!(declaration.kind, DeclarationKind::Extract);
    assert_eq!(declaration.list("formats").map(<[_]>::len), Some(2));
    assert_eq!(declaration.list("analyzers").map(<[_]>::len), Some(2));
    assert_eq!(declaration.list("emits").map(<[_]>::len), Some(2));
    assert_eq!(declaration.boolean("require_location"), Some(true));
    Ok(())
}

#[test]
fn workspace_can_request_upload_and_assert_without_defining_facts()
-> Result<(), Box<dyn std::error::Error>> {
    let source = r#"
upload analyst.proxy {
    extract: sec.def14a
    document: $upload
}
assert analyst.concern {
    subject: $company
    predicate: analyst.claim@1
    evidence: [document.page_42]
    value: "Supplier concentration may be understated"
}
"#;
    let manifest = compile(source, CompileOptions::workspace(LanguageProfile::Virgil))?;
    assert_eq!(manifest.author_plane, AuthorPlane::Workspace);
    assert_eq!(manifest.declarations.len(), 2);
    Ok(())
}

#[test]
fn workspace_cannot_define_fact_semantics() {
    assert!(
        compile(
            "fact tenant.revenue { from: rows\npredicate: revenue@1 }",
            CompileOptions::workspace(LanguageProfile::Virgil)
        )
        .is_err()
    );
}

#[test]
fn workspace_cannot_define_network_sources() {
    assert!(
        compile(
            "source internal { class: web }",
            CompileOptions::workspace(LanguageProfile::Virgil)
        )
        .is_err()
    );
}

#[test]
fn standalone_pipeline_is_not_part_of_the_language() {
    assert!(
        compile(
            "pipeline demo { from: one }",
            CompileOptions::system(LanguageProfile::Virgil)
        )
        .is_err()
    );
}

#[test]
fn subsystem_compiles_lanes_authority_and_projectors() -> Result<(), Box<dyn std::error::Error>> {
    let source = include_str!("../examples/municipal-finance.vir");
    let manifest = compile(source, CompileOptions::system(LanguageProfile::Virgil))?;
    let declaration = manifest
        .declarations
        .iter()
        .find(|value| value.id() == "municipal-finance")
        .ok_or("missing subsystem")?;
    assert_eq!(declaration.kind, DeclarationKind::Subsystem);
    assert_eq!(declaration.list("lanes").map(<[_]>::len), Some(5));
    assert_eq!(declaration.list("authorities").unwrap(), ["facts"]);
    assert_eq!(declaration.list("projectors").map(<[_]>::len), Some(2));
    assert!(
        manifest.declarations.iter().any(|value| {
            value.kind == DeclarationKind::Lane && value.id == "relationship-depth"
        })
    );
    assert!(manifest.declarations.iter().any(|value| {
        value.kind == DeclarationKind::Authority && value.text("owns") == Some("ledger.facts")
    }));
    assert!(
        manifest
            .required_capabilities
            .contains(&Capability::DeploySubsystem)
    );
    assert!(
        manifest
            .required_capabilities
            .contains(&Capability::EmitAuditEvents)
    );
    Ok(())
}

#[test]
fn subsystem_rejects_unversioned_lane_components() {
    let source = include_str!("../examples/municipal-finance.vir")
        .replace("virgil.extract.budget@1.4.0", "virgil.extract.budget");
    assert!(compile(&source, CompileOptions::system(LanguageProfile::Virgil)).is_err());
}

#[test]
fn subsystem_rejects_multiple_writers_for_one_resource() {
    let source = include_str!("../examples/municipal-finance.vir").replace(
        "tantivy.municipal-finance",
        "clickhouse.municipal-financial-facts",
    );
    assert!(compile(&source, CompileOptions::system(LanguageProfile::Virgil)).is_err());
}

#[test]
fn subsystem_rejects_contracts_without_producers() {
    let source = include_str!("../examples/municipal-finance.vir").replace(
        "accepts: [document.normalized]",
        "accepts: [document.unknown]",
    );
    assert!(compile(&source, CompileOptions::system(LanguageProfile::Virgil)).is_err());
}

#[test]
fn system_plane_rejects_user_queries() {
    let source = "query not.system { corpus: public\npredicates: [demo.fact@1] }";
    assert!(compile(source, CompileOptions::system(LanguageProfile::Virgil)).is_err());
}

#[test]
fn missing_contract_fields_are_rejected() {
    assert!(
        compile(
            "extract sec.empty { accepts: document }",
            CompileOptions::system(LanguageProfile::Virgil)
        )
        .is_err()
    );
}

#[test]
fn incomplete_temporal_period_is_rejected() {
    let source = SYSTEM.replace("    period_end: candidate.period_end\n", "");
    assert!(compile(&source, CompileOptions::system(LanguageProfile::Virgil)).is_err());
}

#[test]
fn predicate_revision_is_required() {
    let source = SYSTEM.replace(
        "financial.executive_compensation@1",
        "financial.executive_compensation",
    );
    assert!(compile(&source, CompileOptions::system(LanguageProfile::Virgil)).is_err());
}

#[test]
fn query_limit_is_bounded() {
    let source = "query too.large { corpus: public\npredicates: [demo.fact@1]\nlimit: 10001 }";
    assert!(compile(source, CompileOptions::workspace(LanguageProfile::Virgil)).is_err());
}

#[test]
fn duplicate_declaration_ids_are_rejected() {
    let source = "query same { corpus: public\npredicates: [demo.fact@1] }\nquery same { corpus: public\npredicates: [demo.fact@1] }";
    assert!(compile(source, CompileOptions::workspace(LanguageProfile::Virgil)).is_err());
}

#[test]
fn felix_rejects_undefined_profile_vocabulary() {
    assert!(
        compile(
            "fact sec.revenue { from: candidates\npredicate: revenue@1 }",
            CompileOptions::system(LanguageProfile::Felix)
        )
        .is_err()
    );
}

#[test]
fn errors_include_source_coordinates() {
    let result = compile(
        "\n\nextract broken { accepts: document }",
        CompileOptions::system(LanguageProfile::Virgil),
    );
    let message = match result {
        Ok(_) => String::new(),
        Err(error) => error.to_string(),
    };
    assert!(message.contains("3:1"));
}
