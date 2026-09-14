//! Live NATS behavior for the deployment-scoped work topology.
//!
//! Ignored by default and gated on `VALLED_TEST_NATS_URL`: ordinary
//! `cargo test` must never require a broker, a cluster, or `kubectl`.

use std::time::Duration;

use valang::{CompileOptions, LanguageProfile};
use valle_core::plans::InputTransport;
use valled::{
    deploy::{planner, runtime::RuntimeTopology},
    proto::deploy::{DeploymentConfig, DeploymentPlan},
};

const WORLD: &str = r#"
component raw {
    version: 1.0.0
    schema: "valle:raw@1"
}
component processed {
    version: 1.0.0
    schema: "valle:processed@1"
}
system worker {
    version: 1.0.0
    uses: valle:raw@1.0.0
    match: { all: [raw] }
    reads: [raw]
    writes: [processed]
    run-on: worker
}
world topology-demo {
    version: 1.0.0
    systems: [worker@1.0.0]
}
"#;

fn plan() -> anyhow::Result<DeploymentPlan> {
    let manifest = valang::compile(WORLD, CompileOptions::system(LanguageProfile::Valle))?;
    Ok(planner::compile(
        "manifest",
        &manifest,
        &DeploymentConfig {
            worker_image: "registry.local/vworker:dev".into(),
            plan_bucket: "valle-plans".into(),
            minio_endpoint: "http://unused".into(),
            minio_region: "us-east-1".into(),
            minio_access_key: "development".into(),
            minio_secret_key: "development".into(),
            minio_allow_http: true,
        },
    )?
    .remove(0))
}

#[tokio::test]
#[ignore = "requires VALLED_TEST_NATS_URL"]
async fn consumers_are_deployment_scoped_and_drain_idempotently() -> anyhow::Result<()> {
    let url = std::env::var("VALLED_TEST_NATS_URL")
        .expect("VALLED_TEST_NATS_URL must be set for live NATS tests");
    let topology = RuntimeTopology::connect(&url, Duration::from_secs(86_400)).await?;
    let deployment = plan()?;

    for runner in &deployment.runners {
        topology.ensure_runner_topology(&runner.plan).await?;
    }

    // A freshly created consumer with nothing published has nothing pending
    // and nothing awaiting acknowledgement, so the revision is drained.
    let status = topology.consumer_drain_status(&deployment).await?;
    assert!(status.drained);
    assert_eq!(status.runners.len(), deployment.runners.len());
    assert!(
        status
            .runners
            .iter()
            .all(|runner| runner.num_pending == 0 && runner.num_ack_pending == 0)
    );

    let expected = deployment
        .runners
        .iter()
        .filter_map(|runner| match &runner.plan.transport.input {
            InputTransport::Nats { consumer, .. } => Some(consumer.clone()),
            InputTransport::Local => None,
        })
        .collect::<Vec<_>>();
    let removed = topology.remove_deployment_topology(&deployment).await?;
    assert_eq!(removed, expected);

    // Removing twice is success, and a missing consumer counts as drained
    // rather than as something still holding in-flight work.
    assert!(
        topology
            .remove_deployment_topology(&deployment)
            .await?
            .is_empty()
    );
    assert!(topology.consumer_drain_status(&deployment).await?.drained);

    // The shared streams outlive the deployment and are never removed here.
    let survivor = RuntimeTopology::connect(&url, Duration::from_secs(86_400)).await?;
    for runner in &deployment.runners {
        survivor.ensure_runner_topology(&runner.plan).await?;
    }
    survivor.remove_deployment_topology(&deployment).await?;
    Ok(())
}
