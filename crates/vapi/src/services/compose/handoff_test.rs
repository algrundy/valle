//! Opt-in proof using an isolated SQLx test database and the real daemon.
//! Object storage is in-memory; test actuation deliberately fails so
//! we prove that runtime failures reach Vux, not fabricate Docker readiness.
use super::{ComposerApi, store::PgCompositionStore, submission_tests::request};
use crate::{
    AppState,
    proto::{
        GetCompositionSubmissionRequest, ListDeployedSystemsRequest,
        composer_service_server::ComposerService,
    },
};
use object_store::{ObjectStoreExt, memory::InMemory, path::Path};
use sqlx::ConnectOptions;
use std::{collections::HashSet, sync::Arc, time::Duration};
use tonic::Request;
use uuid::Uuid;
use valled::{
    daemon::{VDaemon, config::VDaemonConfig},
    data::pgsql::postgres::PostgresRepository,
    deploy::{
        actuate::Deployer,
        runtime::{
            DrainStatus, RunnerHealth, RunnerObservation, RunnerObservationStatus, RunnerOutcome,
            RunnerTarget, RuntimeActuator, RuntimeCleanup,
        },
    },
    proto::deploy::{DeploymentConfig, DeploymentPlan},
};

struct FailingActuator;

#[sqlx::test(migrations = "../valled/migrations")]
#[ignore = "requires DATABASE_URL with permission to create an isolated test database"]
async fn two_clients_share_one_pending_composition_submission(pool: sqlx::PgPool) {
    let repository = PostgresRepository::new(pool.clone());
    let first_api = ComposerApi::new(AppState::default())
        .with_store(Arc::new(PgCompositionStore::new(pool.clone())))
        .with_inbox(Arc::new(repository.clone()));
    let second_api = ComposerApi::new(AppState::default())
        .with_store(Arc::new(PgCompositionStore::new(pool)))
        .with_inbox(Arc::new(repository));
    let first = first_api
        .commit_composition(Request::new(request(&first_api).await))
        .await
        .unwrap()
        .into_inner();
    let mut other_request = request(&second_api).await;
    other_request.request_key = "second-client".into();
    let second = second_api
        .commit_composition(Request::new(other_request))
        .await
        .unwrap()
        .into_inner();
    assert!(second.replayed);
    assert_eq!(first.submission_id, second.submission_id);
    let listing = second_api
        .list_deployed_systems(Request::new(ListDeployedSystemsRequest {
            space_id: "sec-research".into(),
        }))
        .await
        .unwrap()
        .into_inner();
    assert!(
        listing.deployments.is_empty(),
        "an inbox receipt is not a deployment"
    );
}

#[tonic::async_trait]
impl RuntimeActuator for FailingActuator {
    fn kind(&self) -> &'static str {
        "test-failing"
    }

    async fn ensure_topology(&self, _deployment: &DeploymentPlan) -> anyhow::Result<()> {
        Ok(())
    }

    async fn apply(&self, deployment: &DeploymentPlan) -> anyhow::Result<Vec<RunnerOutcome>> {
        Ok(deployment
            .runners
            .iter()
            .map(|runner| RunnerOutcome {
                runner_id: runner.plan.tram_id.clone(),
                health: RunnerHealth::failed("test actuation failure"),
                instances: Vec::new(),
            })
            .collect())
    }

    async fn converge(
        &self,
        _deployment: &DeploymentPlan,
        targets: &[RunnerTarget],
    ) -> anyhow::Result<Vec<RunnerObservation>> {
        Ok(targets
            .iter()
            .map(|target| RunnerObservation {
                runner_id: target.runner_id.clone(),
                desired_replicas: target.desired_replicas,
                ready_replicas: 0,
                status: RunnerObservationStatus::failed("test actuation failure"),
                instances: Vec::new(),
            })
            .collect())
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

    async fn sweep_orphans(
        &self,
        _active_deployments: &HashSet<Uuid>,
    ) -> anyhow::Result<Vec<String>> {
        Ok(Vec::new())
    }
}

#[sqlx::test(migrations = "../valled/migrations")]
#[ignore = "requires DATABASE_URL with permission to create an isolated test database"]
async fn composer_inbox_daemon_publishes_plans_and_reports_actuation_failure(pool: sqlx::PgPool) {
    let repository = PostgresRepository::new(pool.clone());
    let api = ComposerApi::new(AppState::default())
        .with_store(Arc::new(PgCompositionStore::new(pool.clone())))
        .with_inbox(Arc::new(repository.clone()));
    let receipt = api
        .commit_composition(Request::new(request(&api).await))
        .await
        .unwrap()
        .into_inner();
    assert!(receipt.accepted);
    assert!(receipt.deployment_id.is_empty());
    let restarted = ComposerApi::new(AppState::default())
        .with_store(Arc::new(PgCompositionStore::new(pool.clone())))
        .with_inbox(Arc::new(repository.clone()));
    let replay = restarted
        .commit_composition(Request::new(request(&restarted).await))
        .await
        .unwrap()
        .into_inner();
    assert!(replay.replayed);
    assert_eq!(receipt.submission_id, replay.submission_id);

    let store = Arc::new(InMemory::new());
    let daemon = VDaemon::new(
        repository.clone(),
        VDaemonConfig {
            submission_recovery_interval: Duration::from_millis(50),
            reconciliation_interval: None,
            claim_batch_size: 4,
            activation_timeout: Duration::from_secs(10),
        },
        Deployer::with_store(
            DeploymentConfig {
                worker_image: "valle/vworker:test".into(),
                plan_bucket: "valle-plans".into(),
                minio_endpoint: String::new(),
                minio_region: String::new(),
                minio_access_key: String::new(),
                minio_secret_key: String::new(),
                minio_allow_http: false,
            },
            store.clone(),
        ),
    )
    .unwrap()
    .with_actuator(Arc::new(FailingActuator));
    let (shutdown, receiver) = tokio::sync::watch::channel(false);
    let url = pool.connect_options().to_url_lossy().to_string();
    let running = tokio::spawn(async move { daemon.run(&url, receiver).await });
    let observed = tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            let status = api
                .get_composition_submission(Request::new(GetCompositionSubmissionRequest {
                    space_id: "sec-research".into(),
                    submission_id: receipt.submission_id.clone(),
                }))
                .await
                .unwrap()
                .into_inner();
            // Wait for the terminal submission, including candidate cleanup.
            // A failed runner alone is an intermediate observation.
            if status.status == "rejected" {
                return status;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await;
    shutdown.send(true).unwrap();
    tokio::time::timeout(Duration::from_secs(5), running)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let observed = observed.expect("daemon consumes the API's durable submission");
    assert_eq!(observed.status, "rejected", "{observed:?}");
    assert!(observed.diagnostic.contains("did not become healthy"));
    assert_eq!(observed.deployments.len(), 1);
    assert_eq!(observed.deployments[0].status, "failed");
    assert_eq!(observed.deployments[0].runners.len(), 2);
    assert!(
        observed.deployments[0]
            .runners
            .iter()
            .all(|runner| runner.status == "stopped"
                && runner.last_error.contains("test actuation failure"))
    );
    let status = repository
        .submission_status(receipt.submission_id.parse().unwrap())
        .await
        .unwrap()
        .unwrap();
    for runner in &status.deployments[0].runners {
        let object = store
            .get(&Path::from(runner.plan_key.as_ref().unwrap().as_str()))
            .await
            .unwrap()
            .bytes()
            .await
            .unwrap();
        assert_eq!(
            blake3::hash(&object).to_hex().as_str(),
            runner.plan_digest.as_deref().unwrap()
        );
    }
}
