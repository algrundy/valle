//! The mission lifecycle against PostgreSQL. Requires `VALLED_TEST_DATABASE_URL`.
//!
//! Scheduling and the cancellation channel are recorded rather than real, so
//! these cases pin the coordinator's own guarantees: one active mission per
//! physical resource, idempotent acceptance, cancellation and deadlines that
//! stop work and end in the right state, and passes and outcomes that can
//! repeat (redelivery, restart, a second coordinator) without changing it.

use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

use async_trait::async_trait;
use chrono::Utc;
use uuid::Uuid;
use valle_core::{
    cancellation::{CancellationCause, JobCancellation},
    components::ContractId,
    jobs::TypedObjectRef,
    objects::{ContentDigest, ObjectRef},
    transport::PublishedOutput,
};

use crate::{
    missions::{
        Mission, MissionState, NewMission,
        coordinator::{AdmittedJob, JobOutcome, JobScheduler, MissionCoordinator, StopSignals},
        store::{AcceptError, Accepted, MissionStore},
    },
    proto::{domain::ScheduleRequest, error::ControlPlaneError},
};

#[derive(Default)]
struct RecordingScheduler {
    requests: Mutex<Vec<ScheduleRequest>>,
    refuse: Option<String>,
}

#[async_trait]
impl JobScheduler for RecordingScheduler {
    async fn schedule(&self, request: ScheduleRequest) -> Result<AdmittedJob, ControlPlaneError> {
        if let Some(reason) = &self.refuse {
            return Err(ControlPlaneError::Invalid(reason.clone()));
        }
        // The same key admits the same job, as `ControlPlane` guarantees.
        let job_id = format!("job-{}", request.idempotency_key);
        self.requests.lock().unwrap().push(request);
        Ok(AdmittedJob {
            job_id,
            dispatch_id: Uuid::now_v7(),
        })
    }
}

#[derive(Default)]
struct RecordingSignals(Mutex<Vec<JobCancellation>>);

#[async_trait]
impl StopSignals for RecordingSignals {
    async fn signal(&self, cancellation: &JobCancellation) -> anyhow::Result<()> {
        self.0.lock().unwrap().push(cancellation.clone());
        Ok(())
    }
}

struct Harness {
    store: MissionStore,
    scheduler: Arc<RecordingScheduler>,
    signals: Arc<RecordingSignals>,
    coordinator: MissionCoordinator,
    _exclusive: tokio::sync::MutexGuard<'static, ()>,
}

/// A coordinator acts on every active mission in the database, as the one
/// production coordinator must. Cases therefore run one at a time, and start
/// by closing anything an interrupted earlier run left active.
static EXCLUSIVE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

async fn harness_with(scheduler: RecordingScheduler, grace: Duration) -> Harness {
    let exclusive = EXCLUSIVE.lock().await;
    let url = std::env::var("VALLED_TEST_DATABASE_URL")
        .expect("VALLED_TEST_DATABASE_URL must be set for database tests");
    let repository = crate::cli::connect(&url).await.unwrap();
    sqlx::query(
        "UPDATE missions SET state = 'failed', detail = 'closed by test setup', \
         finished_at = now() WHERE space_id LIKE 'test-%' \
         AND state IN ('accepted', 'dispatched', 'running', 'stopping')",
    )
    .execute(repository.pool())
    .await
    .unwrap();
    let store = MissionStore::new(repository.pool().clone());
    let (scheduler, signals, coordinator) = coordinator(&store, scheduler, grace);
    Harness {
        store,
        scheduler,
        signals,
        coordinator,
        _exclusive: exclusive,
    }
}

fn coordinator(
    store: &MissionStore,
    scheduler: RecordingScheduler,
    grace: Duration,
) -> (Arc<RecordingScheduler>, Arc<RecordingSignals>, MissionCoordinator) {
    let scheduler = Arc::new(scheduler);
    let signals = Arc::new(RecordingSignals::default());
    let coordinator = MissionCoordinator::new(
        store.clone(),
        scheduler.clone(),
        signals.clone(),
        grace,
    );
    (scheduler, signals, coordinator)
}

async fn harness() -> Harness {
    harness_with(RecordingScheduler::default(), Duration::from_secs(30)).await
}

fn object(key: &str, media_type: &str) -> ObjectRef {
    ObjectRef::immutable(
        "primary",
        "rf-evidence",
        key,
        ContentDigest::blake3(blake3::hash(key.as_bytes()).to_hex().to_string()).unwrap(),
        64,
        media_type,
    )
    .unwrap()
}

/// A fresh space and resource per case, so cases sharing one database never
/// contend for the same receiver.
fn new_mission(resource: &str, deadline_in: Duration) -> NewMission {
    let id = Uuid::now_v7();
    NewMission {
        mission_id: id,
        space_id: format!("test-{id}"),
        idempotency_key: format!("key-{id}"),
        composition_id: "rf-capture".into(),
        composition_revision: 1,
        world_id: "rf-capture-0123456789ab".into(),
        system_id: "rf-receiver".into(),
        binding_id: "receiver".into(),
        resource_key: resource.into(),
        input: TypedObjectRef {
            contract: ContractId::declared("rf.capture-request.v1").unwrap(),
            object: object(&format!("vrf/requests/{id}.json"), "application/json"),
        },
        parameters: serde_json::json!({"schema_version": 1, "centers_hz": [100000000.0]}),
        deadline_at: Utc::now() + chrono::Duration::from_std(deadline_in).unwrap(),
    }
}

fn resource() -> String {
    format!("fixture:test-{}", Uuid::now_v7().simple())
}

async fn accept(harness: &Harness, new: &NewMission) -> Mission {
    match harness.store.accept(new).await.unwrap() {
        Accepted::Created(mission) => mission,
        Accepted::Replayed(_) => panic!("expected a new mission"),
    }
}

async fn reload(harness: &Harness, mission: &Mission) -> Mission {
    harness
        .store
        .get(&mission.space_id, mission.mission_id)
        .await
        .unwrap()
        .unwrap()
}

async fn states(harness: &Harness, mission: &Mission) -> Vec<String> {
    harness
        .store
        .events(mission.mission_id)
        .await
        .unwrap()
        .into_iter()
        .map(|event| event.state)
        .collect()
}

fn outputs() -> Vec<PublishedOutput> {
    vec![
        PublishedOutput {
            contract: ContractId::declared("rf.capture.v1").unwrap(),
            object: object("vrf/capture.json", "application/json"),
            emitted_records: 1,
        },
        PublishedOutput {
            contract: ContractId::declared("rf.iq.v1").unwrap(),
            object: object("vrf/iq.bin", "application/octet-stream"),
            emitted_records: 0,
        },
    ]
}

async fn dispatched(harness: &Harness, new: &NewMission) -> (Mission, String) {
    let created = accept(harness, new).await;
    harness.coordinator.tick().await.unwrap();
    let mission = reload(harness, &created).await;
    assert_eq!(mission.state, MissionState::Dispatched);
    let job_id = mission.job_id.clone().unwrap();
    (mission, job_id)
}

#[tokio::test]
#[ignore = "requires VALLED_TEST_DATABASE_URL"]
async fn a_mission_runs_to_completion_and_keeps_its_evidence() {
    let harness = harness().await;
    let new = new_mission(&resource(), Duration::from_secs(60));
    let (mission, job_id) = dispatched(&harness, &new).await;

    // The job carries the request, the mission's deadline, and a key that
    // re-admits the same job if the coordinator restarts mid-dispatch.
    let request = harness.scheduler.requests.lock().unwrap()[0].clone();
    assert_eq!(request.inputs, vec![new.input.clone()]);
    assert_eq!(request.idempotency_key, format!("mission:{}", new.mission_id));
    assert_eq!(
        request.execution.deadline_unix_ms,
        Some(new.deadline_at.timestamp_millis() as u64)
    );

    harness
        .coordinator
        .apply(&JobOutcome::Started { job_id: job_id.clone() })
        .await
        .unwrap();
    assert_eq!(reload(&harness, &mission).await.state, MissionState::Running);

    harness
        .coordinator
        .apply(&JobOutcome::Succeeded { job_id, outputs: outputs() })
        .await
        .unwrap();
    let finished = reload(&harness, &mission).await;
    assert_eq!(finished.state, MissionState::Completed);
    assert_eq!(finished.outputs, Some(outputs()));
    assert!(finished.finished_at.is_some());
    assert_eq!(
        states(&harness, &mission).await,
        ["accepted", "dispatched", "running", "completed"]
    );
}

#[tokio::test]
#[ignore = "requires VALLED_TEST_DATABASE_URL"]
async fn one_physical_receiver_has_at_most_one_active_mission() {
    let harness = harness().await;
    let receiver = resource();
    let first = accept(&harness, &new_mission(&receiver, Duration::from_secs(60))).await;

    // Another space, another key, the same receiver: refused by the database.
    match harness.store.accept(&new_mission(&receiver, Duration::from_secs(60))).await {
        Err(AcceptError::ResourceBusy { mission_id }) => assert_eq!(mission_id, first.mission_id),
        other => panic!("expected the receiver to be busy, got {other:?}"),
    }

    // Once the first mission ends, the receiver can be claimed again.
    harness.store.request_cancel(&first.space_id, first.mission_id).await.unwrap();
    harness.coordinator.tick().await.unwrap();
    assert_eq!(reload(&harness, &first).await.state, MissionState::Cancelled);
    accept(&harness, &new_mission(&receiver, Duration::from_secs(60))).await;
}

#[tokio::test]
#[ignore = "requires VALLED_TEST_DATABASE_URL"]
async fn a_retried_start_replays_and_a_reused_key_with_another_request_conflicts() {
    let harness = harness().await;
    let new = new_mission(&resource(), Duration::from_secs(60));
    let first = accept(&harness, &new).await;

    let retry = NewMission {
        mission_id: Uuid::now_v7(),
        ..new.clone()
    };
    match harness.store.accept(&retry).await.unwrap() {
        Accepted::Replayed(mission) => assert_eq!(mission.mission_id, first.mission_id),
        Accepted::Created(_) => panic!("a retry must not create a second mission"),
    }

    let different = NewMission {
        mission_id: Uuid::now_v7(),
        parameters: serde_json::json!({"schema_version": 1, "centers_hz": [101000000.0]}),
        ..new
    };
    assert!(matches!(
        harness.store.accept(&different).await,
        Err(AcceptError::KeyConflict)
    ));
}

#[tokio::test]
#[ignore = "requires VALLED_TEST_DATABASE_URL"]
async fn cancelling_before_dispatch_schedules_nothing() {
    let harness = harness().await;
    let created = accept(&harness, &new_mission(&resource(), Duration::from_secs(60))).await;

    harness.store.request_cancel(&created.space_id, created.mission_id).await.unwrap();
    harness.coordinator.tick().await.unwrap();

    assert_eq!(reload(&harness, &created).await.state, MissionState::Cancelled);
    assert!(harness.scheduler.requests.lock().unwrap().is_empty());
    assert!(harness.signals.0.lock().unwrap().is_empty());
}

#[tokio::test]
#[ignore = "requires VALLED_TEST_DATABASE_URL"]
async fn cancelling_a_running_mission_signals_the_job_and_ends_cancelled() {
    let harness = harness().await;
    let (mission, job_id) =
        dispatched(&harness, &new_mission(&resource(), Duration::from_secs(60))).await;
    harness
        .coordinator
        .apply(&JobOutcome::Started { job_id: job_id.clone() })
        .await
        .unwrap();

    harness.store.request_cancel(&mission.space_id, mission.mission_id).await.unwrap();
    harness.coordinator.tick().await.unwrap();
    let stopping = reload(&harness, &mission).await;
    assert_eq!(stopping.state, MissionState::Stopping);
    assert!(stopping.stop_signalled_at.is_some());
    let signal = harness.signals.0.lock().unwrap()[0].clone();
    assert_eq!(signal.job_id, job_id);
    assert_eq!(signal.cause, CancellationCause::Requested);

    // The worker abandons the invocation and dead-letters the delivery.
    let outcome = JobOutcome::DeadLettered {
        job_id,
        reason: "job cancelled: requested by an operator".into(),
    };
    harness.coordinator.apply(&outcome).await.unwrap();
    // Redelivery of the same outcome changes nothing.
    harness.coordinator.apply(&outcome).await.unwrap();
    let cancelled = reload(&harness, &mission).await;
    assert_eq!(cancelled.state, MissionState::Cancelled);
    assert_eq!(cancelled.outputs, None);
    assert_eq!(
        states(&harness, &mission).await,
        ["accepted", "dispatched", "running", "running", "stopping", "cancelled"]
    );
}

#[tokio::test]
#[ignore = "requires VALLED_TEST_DATABASE_URL"]
async fn the_deadline_stops_a_running_mission_and_ends_it_expired() {
    let harness = harness().await;
    let (mission, job_id) =
        dispatched(&harness, &new_mission(&resource(), Duration::from_millis(400))).await;

    tokio::time::sleep(Duration::from_millis(500)).await;
    harness.coordinator.tick().await.unwrap();
    assert_eq!(reload(&harness, &mission).await.state, MissionState::Stopping);
    assert_eq!(
        harness.signals.0.lock().unwrap()[0].cause,
        CancellationCause::Deadline
    );

    harness
        .coordinator
        .apply(&JobOutcome::DeadLettered {
            job_id,
            reason: "job deadline exceeded: operation timed out".into(),
        })
        .await
        .unwrap();
    assert_eq!(reload(&harness, &mission).await.state, MissionState::Expired);
}

#[tokio::test]
#[ignore = "requires VALLED_TEST_DATABASE_URL"]
async fn a_stop_without_any_outcome_closes_after_grace_and_keeps_a_late_result() {
    let harness =
        harness_with(RecordingScheduler::default(), Duration::from_millis(150)).await;
    let (mission, job_id) =
        dispatched(&harness, &new_mission(&resource(), Duration::from_secs(60))).await;

    harness.store.request_cancel(&mission.space_id, mission.mission_id).await.unwrap();
    harness.coordinator.tick().await.unwrap();
    assert_eq!(reload(&harness, &mission).await.state, MissionState::Stopping);

    // The worker never reports (it was lost). The receiver must not stay
    // claimed forever: after the grace period the mission closes.
    tokio::time::sleep(Duration::from_millis(250)).await;
    harness.coordinator.tick().await.unwrap();
    let closed = reload(&harness, &mission).await;
    assert_eq!(closed.state, MissionState::Cancelled);
    accept(&harness, &new_mission(&closed.resource_key, Duration::from_secs(60))).await;

    // A result that still arrives is evidence: kept, without reopening.
    harness
        .coordinator
        .apply(&JobOutcome::Succeeded { job_id, outputs: outputs() })
        .await
        .unwrap();
    let late = reload(&harness, &mission).await;
    assert_eq!(late.state, MissionState::Cancelled);
    assert_eq!(late.outputs, Some(outputs()));
}

#[tokio::test]
#[ignore = "requires VALLED_TEST_DATABASE_URL"]
async fn a_replacement_coordinator_continues_from_the_database() {
    // Coordinators hold no mission state: one admits the job, "crashes", and
    // a fresh one (a restarted Valled) applies the outcome.
    let mut harness = harness().await;
    let (mission, job_id) =
        dispatched(&harness, &new_mission(&resource(), Duration::from_secs(60))).await;

    let (scheduler, signals, coordinator) =
        coordinator(&harness.store, RecordingScheduler::default(), Duration::from_secs(30));
    harness.scheduler = scheduler;
    harness.signals = signals;
    harness.coordinator = coordinator;
    harness.coordinator.tick().await.unwrap();
    // No second job was admitted for the already-dispatched mission.
    assert!(harness.scheduler.requests.lock().unwrap().is_empty());
    harness
        .coordinator
        .apply(&JobOutcome::Succeeded { job_id, outputs: outputs() })
        .await
        .unwrap();
    assert_eq!(
        reload(&harness, &mission).await.state,
        MissionState::Completed
    );
}

#[tokio::test]
#[ignore = "requires VALLED_TEST_DATABASE_URL"]
async fn a_mission_that_cannot_be_scheduled_fails_with_the_reason() {
    let harness = harness_with(
        RecordingScheduler {
            refuse: Some("no promoted deployment for world `w` system `s`".into()),
            ..Default::default()
        },
        Duration::from_secs(30),
    )
    .await;
    let created = accept(&harness, &new_mission(&resource(), Duration::from_secs(60))).await;
    harness.coordinator.tick().await.unwrap();
    let failed = reload(&harness, &created).await;
    assert_eq!(failed.state, MissionState::Failed);
    assert!(failed.detail.unwrap().contains("no promoted deployment"));
}

#[tokio::test]
#[ignore = "requires VALLED_TEST_DATABASE_URL"]
async fn a_failed_acquisition_ends_failed_and_frees_the_receiver() {
    let harness = harness().await;
    let new = new_mission(&resource(), Duration::from_secs(60));
    let (mission, job_id) = dispatched(&harness, &new).await;
    harness
        .coordinator
        .apply(&JobOutcome::DeadLettered {
            job_id,
            reason: "component execution failed: native service rejected the job \
                     (acquisition_failed): receiver acquisition failed"
                .into(),
        })
        .await
        .unwrap();
    let failed = reload(&harness, &mission).await;
    assert_eq!(failed.state, MissionState::Failed);
    assert!(failed.detail.unwrap().contains("acquisition_failed"));
    accept(&harness, &new_mission(&new.resource_key, Duration::from_secs(60))).await;
}

#[tokio::test]
#[ignore = "requires VALLED_TEST_DATABASE_URL"]
async fn outcomes_for_jobs_that_are_not_missions_are_ignored() {
    let harness = harness().await;
    harness
        .coordinator
        .apply(&JobOutcome::Succeeded {
            job_id: format!("unrelated-{}", Uuid::now_v7()),
            outputs: outputs(),
        })
        .await
        .unwrap();
}
