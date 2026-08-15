use virgil_core::plans::InputTransport;
use virgild::deploy::{deploy_config::DeploymentConfig, planner};
use virlang::{CompileOptions, LanguageProfile};

fn config() -> DeploymentConfig {
    DeploymentConfig {
        worker_image: "registry.local/vworker:dev".into(),
        plan_bucket: "virgil-plans".into(),
        minio_endpoint: "http://unused".into(),
        minio_region: "us-east-1".into(),
        minio_access_key: "development".into(),
        minio_secret_key: "development".into(),
        minio_allow_http: true,
    }
}

#[test]
fn compiles_directly_to_a_deployment_plan() -> anyhow::Result<()> {
    let source = include_str!("../../virlang/examples/municipal-finance.vir");
    let manifest = virlang::compile(source, CompileOptions::system(LanguageProfile::Virgil))?;
    let deployment = planner::compile("stored-manifest-digest", &manifest, &config())?;

    assert_eq!(deployment.subsystem_id, "municipal-finance");
    assert_eq!(deployment.manifest_digest, "stored-manifest-digest");
    assert_eq!(deployment.trams.len(), 3);
    assert_eq!(deployment.services.len(), 1);
    assert!(
        deployment
            .trams
            .iter()
            .any(|tram| tram.plan.bindings[0].id == "compile-municipal-facts")
    );
    Ok(())
}

#[test]
fn compatible_components_share_one_deployed_tram() -> anyhow::Result<()> {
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
    let deployment = planner::compile("digest", &manifest, &config())?;
    let tram = &deployment.trams[0];

    assert_eq!(deployment.trams.len(), 1);
    assert_eq!(tram.plan.bindings.len(), 2);
    assert!(
        matches!(&tram.plan.transport.input, InputTransport::Nats { subject, .. } if subject == "virgil.systems.demo.documents.jobs")
    );
    Ok(())
}

#[test]
fn tram_references_are_content_addressed() -> anyhow::Result<()> {
    let source = include_str!("../../virlang/examples/municipal-finance.vir");
    let manifest = virlang::compile(source, CompileOptions::system(LanguageProfile::Virgil))?;
    let deployment = planner::compile("digest", &manifest, &config())?;
    let tram = &deployment.trams[0];
    let bytes = serde_json::to_vec(&tram.plan)?;

    assert_eq!(tram.object.size_bytes(), bytes.len() as u64);
    assert_eq!(
        tram.object.digest().hex(),
        blake3::hash(&bytes).to_hex().as_str()
    );
    assert!(tram.object.object_key().contains("/trams/"));
    Ok(())
}
