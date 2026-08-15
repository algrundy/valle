use virgil_core::{
    components::{ComponentType, HostCapability},
    plans::InputTransport,
};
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
fn compiles_directly_to_deployment_plans() -> anyhow::Result<()> {
    let source = include_str!("../../virlang/examples/municipal-finance.vir");
    let manifest = virlang::compile(source, CompileOptions::system(LanguageProfile::Virgil))?;
    let deployments = planner::compile("stored-manifest-digest", &manifest, &config())?;
    let deployment = &deployments[0];

    assert_eq!(deployments.len(), 1);
    assert_eq!(deployment.subsystem_id, "municipal-finance");
    assert_eq!(deployment.manifest_digest, "stored-manifest-digest");
    assert_eq!(deployment.trams.len(), 3);
    assert!(
        deployment
            .trams
            .iter()
            .flat_map(|tram| &tram.plan.bindings)
            .any(|binding| binding.id == "compile-municipal-facts"
                && binding.component_type == ComponentType::Fact)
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
    let deployments = planner::compile("digest", &manifest, &config())?;
    let deployment = &deployments[0];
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
    let deployments = planner::compile("digest", &manifest, &config())?;
    let deployment = &deployments[0];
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

#[test]
fn creates_one_deployment_for_each_subsystem() -> anyhow::Result<()> {
    let source = r#"
component shared {
 type: worker
 implements: virgil:vact@1.0.0
 version: 1.0.0
 accepts: [document.raw]
 emits: [document.normalized]
}

subsystem alpha {
 version: 1.0.0
 components: [workers/shared@1.0.0]
}
subsystem beta {
 version: 1.0.0
 components: [workers/shared@1.0.0]
}
"#;
    let manifest = virlang::compile(source, CompileOptions::system(LanguageProfile::Virgil))?;
    let deployments = planner::compile("digest", &manifest, &config())?;

    assert_eq!(deployments.len(), 2);
    assert_eq!(deployments[0].subsystem_id, "alpha");
    assert_eq!(deployments[1].subsystem_id, "beta");
    assert_ne!(
        deployments[0].trams[0].object.object_key(),
        deployments[1].trams[0].object.object_key()
    );
    assert!(matches!(
        &deployments[1].trams[0].plan.transport.input,
        InputTransport::Nats { subject, .. }
            if subject == "virgil.systems.beta.shared.jobs"
    ));
    Ok(())
}

#[test]
fn database_clients_are_opt_in_and_read_only() -> anyhow::Result<()> {
    let source = r#"
component reader {
 type: worker
 implements: virgil:vact@1.0.0
 version: 1.0.0
 accepts: [request.query]
 emits: [result.rows]
 clickhouse: readonly
 postgres: none
}
subsystem analytics {
 version: 1.0.0
 components: [workers/reader@1.0.0]
}
"#;
    let manifest = virlang::compile(source, CompileOptions::system(LanguageProfile::Virgil))?;
    let deployments = planner::compile("digest", &manifest, &config())?;
    let binding = &deployments[0].trams[0].plan.bindings[0];
    assert!(
        binding
            .capabilities
            .contains(&HostCapability::ReadClickhouse)
    );
    assert!(!binding.capabilities.contains(&HostCapability::ReadPostgres));
    Ok(())
}
