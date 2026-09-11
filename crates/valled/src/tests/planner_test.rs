use valang::{CompileOptions, LanguageProfile};
use valle_core::{components::HostCapability, plans::InputTransport};
use valled::{deploy::planner, proto::deploy::DeploymentConfig};

fn config() -> DeploymentConfig {
    DeploymentConfig {
        worker_image: "registry.local/vworker:dev".into(),
        plan_bucket: "valle-plans".into(),
        minio_endpoint: "http://unused".into(),
        minio_region: "us-east-1".into(),
        minio_access_key: "development".into(),
        minio_secret_key: "development".into(),
        minio_allow_http: true,
    }
}

#[test]
fn compatible_systems_share_one_runner_and_keep_ecs_queries() -> anyhow::Result<()> {
    let source = r#"
component raw { version: 1.0.0
 schema: valle:raw@1 }
component normalized { version: 1.0.0
 schema: valle:normalized@1 }
component candidate { version: 1.0.0
 schema: valle:candidate@1 }
system first {
 version: 1.0.0
 uses: valle:first@1.0.0
 match: {
     all: [raw]
     changed: [raw]
 }
 reads: [raw]
 writes: [normalized]
 run-on: documents
}
system second {
 version: 1.0.0
 uses: valle:second@1.0.0
 match: {
     all: [normalized]
 }
 reads: [normalized]
 writes: [candidate]
 run-on: documents
}
world demo {
 version: 1.0.0
 systems: [first@1.0.0, second@1.0.0]
}
"#;
    let manifest = valang::compile(source, CompileOptions::system(LanguageProfile::Valle))?;
    let deployments = planner::compile("digest", &manifest, &config())?;
    let runner = &deployments[0].runners[0];
    assert_eq!(deployments[0].runners.len(), 1);
    assert_eq!(runner.plan.bindings.len(), 2);
    assert_eq!(runner.plan.systems.len(), 2);
    assert!(
        runner.plan.systems[0]
            .query
            .changed
            .iter()
            .any(|id| id.as_str() == "raw")
    );
    assert!(matches!(
        &runner.plan.transport.input,
        InputTransport::Nats { subject, .. }
            if subject == &format!(
                "valle.deployments.{}.runners.documents.runs",
                deployments[0].deployment_id.simple()
            )
    ));
    Ok(())
}

#[test]
fn creates_one_deployment_for_each_world() -> anyhow::Result<()> {
    let source = r#"
component shared { version: 1.0.0
 schema: valle:shared@1 }
system run-shared {
 version: 1.0.0
 uses: valle:shared-system@1.0.0
 match: {
     all: [shared]
 }
 reads: [shared]
 writes: [shared]
}
world alpha { version: 1.0.0
 systems: [run-shared@1.0.0] }
world beta { version: 1.0.0
 systems: [run-shared@1.0.0] }
"#;
    let manifest = valang::compile(source, CompileOptions::system(LanguageProfile::Valle))?;
    let deployments = planner::compile("digest", &manifest, &config())?;
    assert_eq!(deployments.len(), 2);
    assert_eq!(deployments[0].world_id, "alpha");
    assert_eq!(deployments[1].world_id, "beta");
    assert_ne!(
        deployments[0].runners[0].object.object_key(),
        deployments[1].runners[0].object.object_key()
    );
    Ok(())
}

#[test]
fn database_clients_are_opt_in_and_read_only() -> anyhow::Result<()> {
    let source = r#"
component request { version: 1.0.0
 schema: valle:request@1 }
component rows { version: 1.0.0
 schema: valle:rows@1 }
system reader {
 version: 1.0.0
 uses: valle:reader@1.0.0
 match: {
     all: [request]
 }
 reads: [request]
 writes: [rows]
 with: {
     clickhouse: readonly
     postgres: none
 }
}
world analytics { version: 1.0.0
 systems: [reader@1.0.0] }
"#;
    let manifest = valang::compile(source, CompileOptions::system(LanguageProfile::Valle))?;
    let deployments = planner::compile("digest", &manifest, &config())?;
    let binding = &deployments[0].runners[0].plan.bindings[0];
    assert!(
        binding
            .capabilities
            .contains(&HostCapability::ReadClickhouse)
    );
    assert!(!binding.capabilities.contains(&HostCapability::ReadPostgres));
    Ok(())
}
