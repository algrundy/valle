//! Proves that `VDaemon::run`'s normal wake cycle no longer calls into any
//! runtime-inspection behavior (`probe_instance`, `prune_unexpected`,
//! `sweep_orphans`): those belonged to the periodic `reconcile_runtime` pass
//! this task removes from the daemon's hot path. Requires a live database
//! because `VDaemon::run` drives real submission-notification and
//! submission-recovery loops against Postgres.

use std::{
    collections::HashSet,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use async_trait::async_trait;
use tokio::sync::watch;
use uuid::Uuid;

use crate::{
    daemon::{VDaemon, config::VDaemonConfig},
    deploy::{
        actuate::Deployer,
        runtime::{
            DrainStatus, ExpectedInstance, InstanceProbe, RunnerOutcome, RuntimeActuator,
            RuntimeCleanup,
        },
    },
    proto::deploy::{DeploymentConfig, DeploymentPlan},
};

#[derive(Default)]
struct InspectionCountingActuator {
    probe_calls: AtomicUsize,
    prune_calls: AtomicUsize,
    sweep_calls: AtomicUsize,
}

#[async_trait]
impl RuntimeActuator for InspectionCountingActuator {
    fn kind(&self) -> &'static str {
        "counting"
    }

    async fn ensure_topology(&self, _deployment: &DeploymentPlan) -> anyhow::Result<()> {
        Ok(())
    }

    async fn apply(&self, _deployment: &DeploymentPlan) -> anyhow::Result<Vec<RunnerOutcome>> {
        Ok(Vec::new())
    }

    async fn cleanup(&self, _deployment: &DeploymentPlan) -> anyhow::Result<RuntimeCleanup> {
        Ok(RuntimeCleanup::default())
    }

    async fn drain_status(&self, _deployment: &DeploymentPlan) -> anyhow::Result<DrainStatus> {
        Ok(DrainStatus {
            drained: true,
            runners: Vec::new(),
        })
    }

    async fn probe_instance(&self, _expected: &ExpectedInstance) -> anyhow::Result<InstanceProbe> {
        self.probe_calls.fetch_add(1, Ordering::SeqCst);
        Ok(InstanceProbe::Failed {
            instance_name: "unused".into(),
            reason: "unused".into(),
        })
    }

    async fn prune_unexpected(
        &self,
        _deployment_id: Uuid,
        _expected_names: &[String],
    ) -> anyhow::Result<Vec<String>> {
        self.prune_calls.fetch_add(1, Ordering::SeqCst);
        Ok(Vec::new())
    }

    async fn sweep_orphans(
        &self,
        _active_deployments: &HashSet<Uuid>,
    ) -> anyhow::Result<Vec<String>> {
        self.sweep_calls.fetch_add(1, Ordering::SeqCst);
        Ok(Vec::new())
    }

    fn instance_name(&self, deployment_id: Uuid, runner_id: &str, replica: u32) -> String {
        format!("{deployment_id}-{runner_id}-{replica}")
    }
}

fn empty_deployer() -> Deployer {
    Deployer::with_store(
        DeploymentConfig {
            worker_image: "unused:dev".into(),
            plan_bucket: "valle-plans".into(),
            minio_endpoint: "http://unused".into(),
            minio_region: "us-east-1".into(),
            minio_access_key: "development".into(),
            minio_secret_key: "development".into(),
            minio_allow_http: true,
        },
        Arc::new(object_store::memory::InMemory::new()),
    )
}

#[tokio::test]
#[ignore = "requires VALLED_TEST_DATABASE_URL"]
async fn normal_wakeups_never_call_runtime_inspection_methods() {
    let url = std::env::var("VALLED_TEST_DATABASE_URL")
        .expect("VALLED_TEST_DATABASE_URL must be set for database tests");
    let repository = crate::cli::connect(&url).await.unwrap();
    let actuator = Arc::new(InspectionCountingActuator::default());

    let daemon = VDaemon::new(
        repository,
        VDaemonConfig {
            submission_recovery_interval: Duration::from_millis(20),
            claim_batch_size: 8,
            activation_timeout: Duration::from_secs(60),
        },
        empty_deployer(),
    )
    .unwrap()
    .with_actuator(actuator.clone());

    let (shutdown_tx, shutdown_rx) = watch::channel(false);
    let database_url = url.clone();
    let handle = tokio::spawn(async move { daemon.run(&database_url, shutdown_rx).await });

    // Long enough for the initial wake plus several submission-recovery
    // ticks (every 20ms) to fire.
    tokio::time::sleep(Duration::from_millis(150)).await;
    shutdown_tx.send(true).ok();
    tokio::time::timeout(Duration::from_secs(5), handle)
        .await
        .expect("daemon did not shut down promptly")
        .unwrap()
        .unwrap();

    assert_eq!(
        actuator.probe_calls.load(Ordering::SeqCst),
        0,
        "no wake cycle should probe any instance"
    );
    assert_eq!(
        actuator.prune_calls.load(Ordering::SeqCst),
        0,
        "no wake cycle should prune unexpected instances"
    );
    assert_eq!(
        actuator.sweep_calls.load(Ordering::SeqCst),
        0,
        "no wake cycle should sweep orphaned instances"
    );
}
