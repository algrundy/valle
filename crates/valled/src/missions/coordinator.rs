//! The mission state machine.
//!
//! Two inputs drive it: periodic passes over active rows ([`tick`]) and job
//! outcomes observed by `observe` ([`apply`]). Both act only through guarded
//! store transitions, so running a pass twice, restarting mid-pass, or seeing
//! an outcome twice leaves the same result.
//!
//! [`tick`]: MissionCoordinator::tick
//! [`apply`]: MissionCoordinator::apply

use std::{sync::Arc, time::Duration};

use async_trait::async_trait;
use chrono::Utc;
use valle_core::{
    cancellation::{
        CANCELLED_REASON_PREFIX, CancellationCause, DEADLINE_REASON_PREFIX, JobCancellation,
        JOB_CANCELLATION_SCHEMA_VERSION,
    },
    context::ExecutionContext,
    transport::PublishedOutput,
};

use super::{Mission, MissionState, StopCause, store::MissionStore};
use crate::{
    proto::{
        domain::{DispatchJob, ScheduleRequest},
        error::ControlPlaneError,
    },
    service::ControlPlane,
};

/// The identity of a job the control plane admitted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdmittedJob {
    pub job_id: String,
    pub dispatch_id: uuid::Uuid,
}

/// Admits a mission's job. `ControlPlane` in production.
#[async_trait]
pub trait JobScheduler: Send + Sync {
    async fn schedule(&self, request: ScheduleRequest) -> Result<AdmittedJob, ControlPlaneError>;
}

#[async_trait]
impl JobScheduler for ControlPlane {
    async fn schedule(&self, request: ScheduleRequest) -> Result<AdmittedJob, ControlPlaneError> {
        let dispatch: DispatchJob = ControlPlane::schedule(self, request).await?;
        Ok(AdmittedJob {
            job_id: dispatch.envelope.job.id,
            dispatch_id: dispatch.dispatch_id,
        })
    }
}

/// Delivers a stop to whatever runs the job (the cancellation bucket).
#[async_trait]
pub trait StopSignals: Send + Sync {
    async fn signal(&self, cancellation: &JobCancellation) -> anyhow::Result<()>;
}

/// What was observed about a job.
#[derive(Debug, Clone, PartialEq)]
pub enum JobOutcome {
    Started { job_id: String },
    Succeeded { job_id: String, outputs: Vec<PublishedOutput> },
    DeadLettered { job_id: String, reason: String },
}

impl JobOutcome {
    pub fn job_id(&self) -> &str {
        match self {
            Self::Started { job_id }
            | Self::Succeeded { job_id, .. }
            | Self::DeadLettered { job_id, .. } => job_id,
        }
    }
}

pub struct MissionCoordinator {
    store: MissionStore,
    scheduler: Arc<dyn JobScheduler>,
    signals: Arc<dyn StopSignals>,
    /// How long a stopped mission waits for its job's outcome before it is
    /// closed anyway. The cancellation record still refuses any late start.
    stop_grace: Duration,
}

impl MissionCoordinator {
    pub fn new(
        store: MissionStore,
        scheduler: Arc<dyn JobScheduler>,
        signals: Arc<dyn StopSignals>,
        stop_grace: Duration,
    ) -> Self {
        Self {
            store,
            scheduler,
            signals,
            stop_grace,
        }
    }

    pub fn store(&self) -> &MissionStore {
        &self.store
    }

    /// One pass over every active mission. A failure on one mission is logged
    /// and retried on the next pass; it never blocks the others.
    pub async fn tick(&self) -> anyhow::Result<()> {
        for mission in self.store.active(256).await? {
            if let Err(error) = self.advance(&mission).await {
                tracing::warn!(mission = %mission.mission_id, error = ?error, "mission pass failed");
            }
        }
        Ok(())
    }

    async fn advance(&self, mission: &Mission) -> anyhow::Result<()> {
        let now = Utc::now();
        match mission.state {
            MissionState::Accepted => {
                if mission.cancel_requested_at.is_some() {
                    self.store
                        .transition(
                            mission.mission_id,
                            &[MissionState::Accepted],
                            MissionState::Cancelled,
                            Some("cancelled before dispatch; nothing ran"),
                        )
                        .await?;
                } else if now >= mission.deadline_at {
                    self.store
                        .transition(
                            mission.mission_id,
                            &[MissionState::Accepted],
                            MissionState::Expired,
                            Some("deadline passed before dispatch; nothing ran"),
                        )
                        .await?;
                } else {
                    self.dispatch(mission).await?;
                }
            }
            MissionState::Dispatched | MissionState::Running => {
                let cause = if mission.cancel_requested_at.is_some() {
                    Some(StopCause::Requested)
                } else if now >= mission.deadline_at {
                    Some(StopCause::Deadline)
                } else {
                    None
                };
                if let Some(cause) = cause
                    && self.store.begin_stop(mission.mission_id, cause).await?
                {
                    self.signal(mission, cause).await?;
                }
            }
            MissionState::Stopping => {
                let cause = mission.stop_cause.unwrap_or(StopCause::Requested);
                if mission.stop_signalled_at.is_none() {
                    // The signal may not have been written before a restart.
                    self.signal(mission, cause).await?;
                }
                let signalled = mission.stop_signalled_at.unwrap_or(now);
                if now >= signalled + self.stop_grace {
                    self.store
                        .transition(
                            mission.mission_id,
                            &[MissionState::Stopping],
                            cause.terminal(),
                            Some(
                                "no outcome reported within the stop grace period; the job is \
                                 recorded as cancelled and any later start is refused",
                            ),
                        )
                        .await?;
                }
            }
            terminal => anyhow::bail!("{} is not an active state", terminal.as_str()),
        }
        Ok(())
    }

    async fn dispatch(&self, mission: &Mission) -> anyhow::Result<()> {
        let execution = ExecutionContext {
            deadline_unix_ms: Some(mission.deadline_at.timestamp_millis().max(0) as u64),
            ..ExecutionContext::public(&mission.execution_id, &mission.trace_id)
        };
        // The key is the mission: a coordinator that crashes after admitting
        // the job and before recording it admits the same job again.
        let request = ScheduleRequest {
            execution,
            world_id: mission.world_id.clone(),
            system_id: mission.system_id.clone(),
            inputs: vec![mission.input.clone()],
            idempotency_key: format!("mission:{}", mission.mission_id),
            transform_id: None,
        };
        match self.scheduler.schedule(request).await {
            Ok(admitted) => {
                self.store
                    .mark_dispatched(mission.mission_id, &admitted.job_id, admitted.dispatch_id)
                    .await?;
            }
            Err(
                error @ (ControlPlaneError::Postgres(_)
                | ControlPlaneError::Publication(_)
                | ControlPlaneError::Internal(_)),
            ) => {
                // Transient: the next pass retries with the same key.
                tracing::warn!(mission = %mission.mission_id, %error, "mission dispatch deferred");
            }
            Err(error) => {
                self.store
                    .transition(
                        mission.mission_id,
                        &[MissionState::Accepted],
                        MissionState::Failed,
                        Some(&format!("could not be scheduled: {error}")),
                    )
                    .await?;
            }
        }
        Ok(())
    }

    async fn signal(&self, mission: &Mission, cause: StopCause) -> anyhow::Result<()> {
        let Some(job_id) = &mission.job_id else {
            return Ok(());
        };
        self.signals
            .signal(&JobCancellation {
                schema_version: JOB_CANCELLATION_SCHEMA_VERSION,
                job_id: job_id.clone(),
                cause: match cause {
                    StopCause::Requested => CancellationCause::Requested,
                    StopCause::Deadline => CancellationCause::Deadline,
                },
                requested_unix_ms: Utc::now().timestamp_millis().max(0) as u64,
            })
            .await?;
        self.store.record_stop_signal(mission.mission_id).await
    }

    /// Applies an observed outcome. Outcomes for jobs that are not missions
    /// are ignored.
    pub async fn apply(&self, outcome: &JobOutcome) -> anyhow::Result<()> {
        let Some(mission) = self.store.by_job(outcome.job_id()).await? else {
            return Ok(());
        };
        match outcome {
            JobOutcome::Started { .. } => {
                self.store
                    .transition(
                        mission.mission_id,
                        &[MissionState::Dispatched],
                        MissionState::Running,
                        Some("a worker started the job"),
                    )
                    .await?;
            }
            JobOutcome::Succeeded { outputs, .. } => {
                if mission.state.is_terminal() {
                    self.store
                        .record_late_outputs(mission.mission_id, outputs)
                        .await?;
                } else {
                    let detail = if mission.state == MissionState::Stopping {
                        "completed before the stop took effect; evidence committed"
                    } else {
                        "completed; evidence committed"
                    };
                    self.store
                        .complete(mission.mission_id, outputs, detail)
                        .await?;
                }
            }
            JobOutcome::DeadLettered { reason, .. } => {
                if mission.state.is_terminal() {
                    return Ok(());
                }
                let to = match mission.stop_cause {
                    Some(cause) => cause.terminal(),
                    None if reason.starts_with(CANCELLED_REASON_PREFIX) => MissionState::Cancelled,
                    None if reason.starts_with(DEADLINE_REASON_PREFIX)
                        || Utc::now() >= mission.deadline_at =>
                    {
                        MissionState::Expired
                    }
                    None => MissionState::Failed,
                };
                self.store
                    .transition(
                        mission.mission_id,
                        &[
                            MissionState::Accepted,
                            MissionState::Dispatched,
                            MissionState::Running,
                            MissionState::Stopping,
                        ],
                        to,
                        Some(reason),
                    )
                    .await?;
            }
        }
        Ok(())
    }

    /// Passes until `shutdown` changes, every `interval`.
    pub async fn run(
        self: Arc<Self>,
        interval: Duration,
        mut shutdown: tokio::sync::watch::Receiver<bool>,
    ) -> anyhow::Result<()> {
        let mut ticker = tokio::time::interval(interval);
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                _ = ticker.tick() => {
                    if let Err(error) = self.tick().await {
                        // Lost database connectivity: deadlines are stored, so
                        // they are enforced as soon as the next pass succeeds.
                        tracing::warn!(error = ?error, "mission pass could not run");
                    }
                }
                changed = shutdown.changed() => {
                    if changed.is_err() || *shutdown.borrow() {
                        return Ok(());
                    }
                }
            }
        }
    }
}
