//! PostgreSQL persistence for missions.
//!
//! Each transition is one statement that updates the row only from the states
//! it may legally leave and appends the matching `mission_events` row, so a
//! duplicate outcome (JetStream redelivery, a coordinator restart) changes
//! nothing and the event history cannot disagree with the state.

use chrono::{DateTime, Utc};
use sqlx::{PgPool, Row, postgres::PgRow};
use uuid::Uuid;
use valle_core::transport::PublishedOutput;

use super::{Mission, MissionEvent, MissionState, NewMission, StopCause};

pub const ACTIVE_STATES: [&str; 4] = ["accepted", "dispatched", "running", "stopping"];

#[derive(Debug)]
pub enum Accepted {
    Created(Mission),
    /// The same request was accepted earlier under this key.
    Replayed(Mission),
}

#[derive(Debug, thiserror::Error)]
pub enum AcceptError {
    #[error("this request key was already used for a different mission request")]
    KeyConflict,
    #[error("the resource is held by active mission {mission_id}")]
    ResourceBusy { mission_id: Uuid },
    #[error(transparent)]
    Database(#[from] sqlx::Error),
    #[error(transparent)]
    Invalid(#[from] anyhow::Error),
}

#[derive(Clone)]
pub struct MissionStore {
    pool: PgPool,
}

const COLUMNS: &str = "mission_id, space_id, composition_id, composition_revision, world_id, \
    system_id, binding_id, resource_key, input, parameters, state, detail, deadline_at, \
    cancel_requested_at, stop_cause, stop_signalled_at, execution_id, trace_id, job_id, \
    dispatch_id, outputs, created_at, updated_at, finished_at";

impl MissionStore {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }

    /// Durably accepts a mission, or replays the one accepted under the same
    /// key. A second active mission on the same resource is refused by the
    /// database, whichever client or world asks.
    pub async fn accept(&self, mission: &NewMission) -> Result<Accepted, AcceptError> {
        let digest = mission.request_digest()?;
        let mut transaction = self.pool.begin().await?;
        let inserted = sqlx::query(&format!(
            "INSERT INTO missions (mission_id, space_id, idempotency_key, request_digest, \
             composition_id, composition_revision, world_id, system_id, binding_id, \
             resource_key, input, parameters, state, detail, deadline_at, execution_id, trace_id) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, 'accepted', NULL, $13, $14, $15) \
             ON CONFLICT ON CONSTRAINT missions_idempotency DO NOTHING \
             RETURNING {COLUMNS}"
        ))
        .bind(mission.mission_id)
        .bind(&mission.space_id)
        .bind(&mission.idempotency_key)
        .bind(&digest)
        .bind(&mission.composition_id)
        .bind(mission.composition_revision)
        .bind(&mission.world_id)
        .bind(&mission.system_id)
        .bind(&mission.binding_id)
        .bind(&mission.resource_key)
        .bind(sqlx::types::Json(&mission.input))
        .bind(sqlx::types::Json(&mission.parameters))
        .bind(mission.deadline_at)
        .bind(format!("mission-{}", mission.mission_id))
        .bind(format!("mission-trace-{}", mission.mission_id))
        .fetch_optional(&mut *transaction)
        .await;

        match inserted {
            Ok(Some(row)) => {
                let created = mission_from(&row)?;
                sqlx::query(
                    "INSERT INTO mission_events (mission_id, state, detail) \
                     VALUES ($1, 'accepted', 'accepted; awaiting dispatch')",
                )
                .bind(created.mission_id)
                .execute(&mut *transaction)
                .await?;
                transaction.commit().await?;
                Ok(Accepted::Created(created))
            }
            Ok(None) => {
                transaction.rollback().await?;
                let row = sqlx::query(&format!(
                    "SELECT {COLUMNS}, request_digest FROM missions \
                     WHERE space_id = $1 AND idempotency_key = $2"
                ))
                .bind(&mission.space_id)
                .bind(&mission.idempotency_key)
                .fetch_one(&self.pool)
                .await?;
                let recorded: String = row.try_get("request_digest")?;
                if recorded != digest {
                    return Err(AcceptError::KeyConflict);
                }
                Ok(Accepted::Replayed(mission_from(&row)?))
            }
            Err(sqlx::Error::Database(error))
                if error.constraint() == Some("missions_one_active_per_resource") =>
            {
                transaction.rollback().await?;
                let holder: Uuid = sqlx::query_scalar(
                    "SELECT mission_id FROM missions WHERE resource_key = $1 \
                     AND state = ANY($2) LIMIT 1",
                )
                .bind(&mission.resource_key)
                .bind(&ACTIVE_STATES[..])
                .fetch_optional(&self.pool)
                .await?
                .unwrap_or_default();
                Err(AcceptError::ResourceBusy { mission_id: holder })
            }
            Err(error) => Err(error.into()),
        }
    }

    pub async fn get(&self, space_id: &str, mission_id: Uuid) -> anyhow::Result<Option<Mission>> {
        sqlx::query(&format!(
            "SELECT {COLUMNS} FROM missions WHERE space_id = $1 AND mission_id = $2"
        ))
        .bind(space_id)
        .bind(mission_id)
        .fetch_optional(&self.pool)
        .await?
        .map(|row| mission_from(&row))
        .transpose()
    }

    pub async fn list(&self, space_id: &str, limit: i64) -> anyhow::Result<Vec<Mission>> {
        sqlx::query(&format!(
            "SELECT {COLUMNS} FROM missions WHERE space_id = $1 \
             ORDER BY created_at DESC LIMIT $2"
        ))
        .bind(space_id)
        .bind(limit)
        .fetch_all(&self.pool)
        .await?
        .iter()
        .map(mission_from)
        .collect()
    }

    pub async fn events(&self, mission_id: Uuid) -> anyhow::Result<Vec<MissionEvent>> {
        let rows = sqlx::query(
            "SELECT sequence, state, detail, occurred_at FROM mission_events \
             WHERE mission_id = $1 ORDER BY sequence",
        )
        .bind(mission_id)
        .fetch_all(&self.pool)
        .await?;
        rows.iter()
            .map(|row| {
                Ok(MissionEvent {
                    sequence: row.try_get("sequence")?,
                    state: row.try_get("state")?,
                    detail: row.try_get("detail")?,
                    occurred_at: row.try_get("occurred_at")?,
                })
            })
            .collect()
    }

    /// Records the request; the coordinator acts on it. Idempotent, and a
    /// no-op for a mission that already finished.
    pub async fn request_cancel(
        &self,
        space_id: &str,
        mission_id: Uuid,
    ) -> anyhow::Result<Option<Mission>> {
        let updated = sqlx::query(
            "UPDATE missions SET cancel_requested_at = now(), updated_at = now() \
             WHERE space_id = $1 AND mission_id = $2 AND state = ANY($3) \
             AND cancel_requested_at IS NULL RETURNING state",
        )
        .bind(space_id)
        .bind(mission_id)
        .bind(&ACTIVE_STATES[..])
        .fetch_optional(&self.pool)
        .await?;
        if let Some(row) = updated {
            let state: String = row.try_get("state")?;
            self.event_text(mission_id, &state, Some("cancellation requested"))
                .await?;
        }
        self.get(space_id, mission_id).await
    }

    /// Active missions, oldest first, for one coordinator pass.
    pub async fn active(&self, limit: i64) -> anyhow::Result<Vec<Mission>> {
        sqlx::query(&format!(
            "SELECT {COLUMNS} FROM missions WHERE state = ANY($1) \
             ORDER BY created_at LIMIT $2"
        ))
        .bind(&ACTIVE_STATES[..])
        .bind(limit)
        .fetch_all(&self.pool)
        .await?
        .iter()
        .map(mission_from)
        .collect()
    }

    pub async fn by_job(&self, job_id: &str) -> anyhow::Result<Option<Mission>> {
        sqlx::query(&format!("SELECT {COLUMNS} FROM missions WHERE job_id = $1"))
            .bind(job_id)
            .fetch_optional(&self.pool)
            .await?
            .map(|row| mission_from(&row))
            .transpose()
    }

    pub async fn mark_dispatched(
        &self,
        mission_id: Uuid,
        job_id: &str,
        dispatch_id: Uuid,
    ) -> anyhow::Result<bool> {
        self.transition_with(
            mission_id,
            &[MissionState::Accepted],
            MissionState::Dispatched,
            Some(&format!("job {job_id} admitted")),
            Extra::Dispatched {
                job_id,
                dispatch_id,
            },
        )
        .await
    }

    /// Moves between states when the mission is in one of `from`. Terminal
    /// targets also stamp `finished_at`.
    pub async fn transition(
        &self,
        mission_id: Uuid,
        from: &[MissionState],
        to: MissionState,
        detail: Option<&str>,
    ) -> anyhow::Result<bool> {
        self.transition_with(mission_id, from, to, detail, Extra::None)
            .await
    }

    pub async fn begin_stop(&self, mission_id: Uuid, cause: StopCause) -> anyhow::Result<bool> {
        let detail = match cause {
            StopCause::Requested => "stopping: cancellation requested",
            StopCause::Deadline => "stopping: mission deadline passed",
        };
        self.transition_with(
            mission_id,
            &[MissionState::Dispatched, MissionState::Running],
            MissionState::Stopping,
            Some(detail),
            Extra::StopCause(cause),
        )
        .await
    }

    pub async fn record_stop_signal(&self, mission_id: Uuid) -> anyhow::Result<()> {
        sqlx::query(
            "UPDATE missions SET stop_signalled_at = now(), updated_at = now() \
             WHERE mission_id = $1 AND stop_signalled_at IS NULL",
        )
        .bind(mission_id)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn complete(
        &self,
        mission_id: Uuid,
        outputs: &[PublishedOutput],
        detail: &str,
    ) -> anyhow::Result<bool> {
        self.transition_with(
            mission_id,
            &[
                MissionState::Dispatched,
                MissionState::Running,
                MissionState::Stopping,
            ],
            MissionState::Completed,
            Some(detail),
            Extra::Outputs(outputs),
        )
        .await
    }

    /// A result that arrived after the mission was already closed is still
    /// evidence; keep it without reopening the mission.
    pub async fn record_late_outputs(
        &self,
        mission_id: Uuid,
        outputs: &[PublishedOutput],
    ) -> anyhow::Result<()> {
        let updated = sqlx::query(
            "UPDATE missions SET outputs = $2, updated_at = now() \
             WHERE mission_id = $1 AND outputs IS NULL RETURNING state",
        )
        .bind(mission_id)
        .bind(sqlx::types::Json(outputs.to_vec()))
        .fetch_optional(&self.pool)
        .await?;
        if let Some(row) = updated {
            let state: String = row.try_get("state")?;
            self.event_text(
                mission_id,
                &state,
                Some("a result arrived after the mission closed; outputs recorded"),
            )
            .await?;
        }
        Ok(())
    }

    pub async fn event(
        &self,
        mission_id: Uuid,
        state: MissionState,
        detail: Option<&str>,
    ) -> anyhow::Result<()> {
        self.event_text(mission_id, state.as_str(), detail).await
    }

    async fn event_text(
        &self,
        mission_id: Uuid,
        state: &str,
        detail: Option<&str>,
    ) -> anyhow::Result<()> {
        sqlx::query("INSERT INTO mission_events (mission_id, state, detail) VALUES ($1, $2, $3)")
            .bind(mission_id)
            .bind(state)
            .bind(detail)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    async fn transition_with(
        &self,
        mission_id: Uuid,
        from: &[MissionState],
        to: MissionState,
        detail: Option<&str>,
        extra: Extra<'_>,
    ) -> anyhow::Result<bool> {
        let from: Vec<&str> = from.iter().map(|state| state.as_str()).collect();
        let finished = if to.is_terminal() {
            ", finished_at = now()"
        } else {
            ""
        };
        let columns = match extra {
            Extra::None => "",
            Extra::Dispatched { .. } => ", job_id = $5, dispatch_id = $6",
            Extra::StopCause(_) => ", stop_cause = $5",
            Extra::Outputs(_) => ", outputs = $5",
        };
        let statement = format!(
            "WITH changed AS (UPDATE missions SET state = $3, detail = $4, updated_at = now() \
             {finished}{columns} WHERE mission_id = $1 AND state = ANY($2) \
             RETURNING mission_id, state, detail) \
             INSERT INTO mission_events (mission_id, state, detail) \
             SELECT mission_id, state, detail FROM changed RETURNING sequence"
        );
        let query = sqlx::query(&statement)
            .bind(mission_id)
            .bind(from)
            .bind(to.as_str())
            .bind(detail);
        let query = match extra {
            Extra::None => query,
            Extra::Dispatched {
                job_id,
                dispatch_id,
            } => query.bind(job_id).bind(dispatch_id),
            Extra::StopCause(cause) => query.bind(cause.as_str()),
            Extra::Outputs(outputs) => query.bind(sqlx::types::Json(outputs)),
        };
        Ok(query.fetch_optional(&self.pool).await?.is_some())
    }
}

/// Columns a transition sets besides state and detail.
enum Extra<'a> {
    None,
    Dispatched { job_id: &'a str, dispatch_id: Uuid },
    StopCause(StopCause),
    Outputs(&'a [PublishedOutput]),
}

fn mission_from(row: &PgRow) -> anyhow::Result<Mission> {
    let state: String = row.try_get("state")?;
    let stop_cause: Option<String> = row.try_get("stop_cause")?;
    Ok(Mission {
        mission_id: row.try_get("mission_id")?,
        space_id: row.try_get("space_id")?,
        composition_id: row.try_get("composition_id")?,
        composition_revision: row.try_get("composition_revision")?,
        world_id: row.try_get("world_id")?,
        system_id: row.try_get("system_id")?,
        binding_id: row.try_get("binding_id")?,
        resource_key: row.try_get("resource_key")?,
        input: row
            .try_get::<sqlx::types::Json<valle_core::jobs::TypedObjectRef>, _>("input")?
            .0,
        parameters: row
            .try_get::<sqlx::types::Json<serde_json::Value>, _>("parameters")?
            .0,
        state: MissionState::parse(&state)?,
        detail: row.try_get("detail")?,
        deadline_at: row.try_get::<DateTime<Utc>, _>("deadline_at")?,
        cancel_requested_at: row.try_get("cancel_requested_at")?,
        stop_cause: stop_cause.as_deref().and_then(StopCause::parse),
        stop_signalled_at: row.try_get("stop_signalled_at")?,
        execution_id: row.try_get("execution_id")?,
        trace_id: row.try_get("trace_id")?,
        job_id: row.try_get("job_id")?,
        dispatch_id: row.try_get("dispatch_id")?,
        outputs: row
            .try_get::<Option<sqlx::types::Json<Vec<PublishedOutput>>>, _>("outputs")?
            .map(|outputs| outputs.0),
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
        finished_at: row.try_get("finished_at")?,
    })
}
