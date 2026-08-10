use virlang::{
    AuthorPlane, Capability, CompileOptions, LanguageProfile, ManifestDeclaration, compile,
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
    let ManifestDeclaration::Fact(fact) = declaration else {
        return Err("wrong declaration kind".into());
    };
    assert_eq!(fact.revision, 2);
    assert_eq!(fact.plan.predicate.revision, 1);
    assert!(fact.plan.temporal.period_start.is_some());
    assert!(fact.plan.temporal.period_end.is_some());
    assert_eq!(fact.plan.evidence.source_fields.len(), 2);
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
    let ManifestDeclaration::Extract(extract) = declaration else {
        return Err("wrong declaration kind".into());
    };
    assert_eq!(extract.plan.accepts.formats.len(), 2);
    assert_eq!(extract.plan.analyzers.len(), 2);
    assert_eq!(extract.plan.emits.len(), 2);
    assert!(extract.plan.evidence.require_location);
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
    let ManifestDeclaration::Subsystem(subsystem) = declaration else {
        return Err("wrong declaration kind".into());
    };
    assert_eq!(subsystem.plan.lanes.len(), 5);
    assert_eq!(subsystem.plan.authorities, ["facts"]);
    assert_eq!(subsystem.plan.projectors.len(), 2);
    assert!(manifest.declarations.iter().any(
        |value| matches!(value, ManifestDeclaration::Lane(lane) if lane.id == "relationship-depth")
    ));
    assert!(manifest.declarations.iter().any(|value| matches!(value, ManifestDeclaration::Authority(authority) if authority.plan.owns == "ledger.facts")));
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
