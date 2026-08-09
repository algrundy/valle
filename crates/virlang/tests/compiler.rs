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
query sec.compensation {
    corpus: combined
    predicates: [financial.executive_compensation@1]
    filters: [subject:equal:$company]
    order_by: [period_end:descending]
    limit: 100
}
compare sec.compensation_change {
    left: sec.compensation
    right: sec.compensation
    match_on: [subject, predicate, unit]
    calculation: percent_change
}
"#;

#[test]
fn system_source_compiles_to_deterministic_manifest() -> Result<(), Box<dyn std::error::Error>> {
    let options = CompileOptions::system(LanguageProfile::Virgil);
    let first = compile(SYSTEM, options)?;
    let second = compile(SYSTEM, options)?;
    assert_eq!(first, second);
    assert_eq!(first.declarations.len(), 8);
    assert!(first.source_digest.starts_with("sha256:"));
    assert!(first.manifest_digest.starts_with("sha256:"));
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
fn subsystem_compiles_typed_topology_and_snoopRequired_policy() -> Result<(), Box<dyn std::error::Error>> {
    let source = r#"
component virgil.csv-to-json {
    implements: virgil:vact-demo@0.1.0
    version: 0.1.0
    abi: virgil:vact-demo@0.1.0
    accepts: [document.csv]
    emits: [records.csv.json]
}
subsystem csv-transform {
    worker: vworker
    replicas: 2
    concurrency: 4
    consumes: [virgil.jobs.csv-transform=>document.csv]
    produces: [virgil.results.csv-transform=>records.csv.json]
    pipeline: [virgil.csv-to-json@0.1.0]
    memory_bytes: 268435456
    cpu_millis: 1000
    artifact_cache_bytes: 268435456
    compiled_cache_bytes: 268435456
    scope: public
    audit_subject: virgil.audit.csv-transform
    audit_failure: required
}
"#;
    let manifest = compile(source, CompileOptions::system(LanguageProfile::Virgil))?;
    let declaration = manifest
        .declarations
        .iter()
        .find(|value| value.id() == "csv-transform")
        .ok_or("missing subsystem")?;
    let ManifestDeclaration::Subsystem(subsystem) = declaration else {
        return Err("wrong declaration kind".into());
    };
    assert_eq!(subsystem.plan.worker.0, "vworker");
    assert_eq!(subsystem.plan.replicas, 2);
    assert_eq!(subsystem.plan.concurrency, 4);
    assert_eq!(
        subsystem.plan.consumes[0].subject,
        "virgil.jobs.csv-transform"
    );
    assert_eq!(subsystem.plan.pipeline[0].version, "0.1.0");
    assert_eq!(
        subsystem.plan.audit.failure_policy,
        virlang::AuditFailurePolicy::Required
    );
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
fn subsystem_rejects_wildcard_subjects_and_unversioned_components() {
    let wildcard = r#"
subsystem bad {
    worker: vworker
    consumes: [virgil.jobs.*=>document.csv]
    produces: [virgil.results.bad=>records.csv.json]
    pipeline: [virgil.csv-to-json@0.1.0]
    scope: public
    audit_subject: virgil.audit.bad
    audit_failure: required
}
"#;
    assert!(compile(wildcard, CompileOptions::system(LanguageProfile::Virgil)).is_err());
    let unversioned = wildcard
        .replace("virgil.jobs.*", "virgil.jobs.bad")
        .replace("virgil.csv-to-json@0.1.0", "virgil.csv-to-json");
    assert!(
        compile(
            &unversioned,
            CompileOptions::system(LanguageProfile::Virgil)
        )
        .is_err()
    );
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
    let source = SYSTEM.replace("limit: 100", "limit: 10001");
    assert!(compile(&source, CompileOptions::system(LanguageProfile::Virgil)).is_err());
}

#[test]
fn duplicate_declaration_ids_are_rejected() {
    let source = "query same { corpus: public\npredicates: [demo.fact@1] }\nquery same { corpus: public\npredicates: [demo.fact@1] }";
    assert!(compile(source, CompileOptions::system(LanguageProfile::Virgil)).is_err());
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
