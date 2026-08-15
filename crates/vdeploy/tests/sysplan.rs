use virgil_core::plans::InputTransport;
use virlang::{CompileOptions, LanguageProfile};

#[test]
fn lowers_manifest_to_sysplan_and_trams() -> anyhow::Result<()> {
    let source = include_str!("../../virlang/examples/municipal-finance.vir");
    let manifest = virlang::compile(source, CompileOptions::system(LanguageProfile::Virgil))?;
    let plan = vdeploy::compile(&manifest)?;
    assert_eq!(plan.subsystem_id, "municipal-finance");
    assert_eq!(plan.trams.len(), 3);
    assert_eq!(plan.services.len(), 1);
    assert!(
        plan.trams
            .iter()
            .any(|tram| tram.bindings[0].id == "compile-municipal-facts")
    );
    Ok(())
}

#[test]
fn compatible_components_can_share_a_tram() -> anyhow::Result<()> {
    let source = r#"
component first {
 type: worker
 implements: virgil:vact@1.0.0
 version: 1.0.0
 accepts: [document.raw]
 emits: [document.normalized]
 tram: documents
}
component second {
 type: worker
 implements: virgil:vact@1.0.0
 version: 1.0.0
 accepts: [document.normalized]
 emits: [fact.candidate]
 tram: documents
}
subsystem demo {
 version: 1.0.0
 components: [workers/first@1.0.0, workers/second@1.0.0]
}
"#;
    let manifest = virlang::compile(source, CompileOptions::system(LanguageProfile::Virgil))?;
    let plan = vdeploy::compile(&manifest)?;
    assert_eq!(plan.trams.len(), 1);
    assert_eq!(plan.trams[0].bindings.len(), 2);
    assert!(
        matches!(&plan.trams[0].transport.input, InputTransport::Nats { subject, .. } if subject == "virgil.systems.demo.documents.jobs")
    );
    Ok(())
}

#[test]
fn encoded_trams_are_canonical_and_content_addressed() -> anyhow::Result<()> {
    let source = include_str!("../../virlang/examples/municipal-finance.vir");
    let manifest = virlang::compile(source, CompileOptions::system(LanguageProfile::Virgil))?;
    let plan = vdeploy::compile(&manifest)?;
    let (a, digest_a) = vdeploy::encode_tram(&plan.trams[0])?;
    let decoded = serde_json::from_slice(&a)?;
    let (b, digest_b) = vdeploy::encode_tram(&decoded)?;
    assert_eq!(a, b);
    assert_eq!(digest_a, digest_b);
    assert!(vdeploy::tram_object_key(&decoded, &digest_a).contains("/trams/"));
    Ok(())
}
