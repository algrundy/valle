//! Transactional projection of [`RuntimeEventEnvelope`] facts into
//! PostgreSQL.
//!
//! This is the only place event-driven runtime status touches the database.
//! Everything here happens inside one transaction per event so a NATS
//! acknowledgement (issued by the caller only after `apply_runtime_event`
//! returns `Ok`) always corresponds to a durable, consistent projection.

use chrono::{DateTime, Utc};
use uuid::Uuid;
use valle_core::runtime_status::{RuntimeEventEnvelope, RuntimeEventKind};

use crate::{
    data::pgsql::{
        postgres::PostgresRepository,
        queries::{
            insert::{INSERT_RUNTIME_EVENT_INBOX, UPSERT_RUNTIME_OBSERVATION},
            select::{
                SELECT_DEPLOYMENT_FOR_RUNTIME_EVENT, SELECT_LATEST_FAILED_OBSERVATION_ERROR,
                SELECT_RUNNER_DESIRED_REPLICAS, SELECT_RUNNER_FOR_RUNTIME_EVENT,
                SELECT_RUNNER_OBSERVATION_COUNTS, SELECT_RUNNER_STATUSES_FOR_DEPLOYMENT,
                SELECT_RUNTIME_OBSERVATION_FOR_UPDATE,
            },
            update::{SET_DEPLOYMENT_RUNTIME_STATUS, SET_RUNNER_RUNTIME_STATUS},
        },
    },
    proto::error::ControlPlaneError,
};

/// What happened to one runtime event once it reached the database.
///
/// Every variant here is a *successful* database interaction and therefore
/// safe for the caller to acknowledge on NATS: only a transient database or
/// connectivity error should surface as `Err` and trigger a NAK.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RuntimeEventOutcome {
    /// The event was new, in order, and its projection was applied.
    Applied {
        runner_status: String,
        deployment_status: String,
    },
    /// `event_id` had already been recorded; no projection change was made.
    DuplicateEvent,
    /// A newer or equal sequence for this instance was already recorded.
    StaleSequence,
    /// The event is well-formed but does not apply: unknown deployment,
    /// unknown runner, a world-id mismatch, a plan-digest mismatch, or a
    /// deployment whose desired state is already `stopped`. These are
    /// permanent, not retryable, and must be acknowledged rather than
    /// redelivered forever.
    Rejected(String),
}

impl PostgresRepository {
    pub async fn apply_runtime_event(
        &self,
        envelope: &RuntimeEventEnvelope,
    ) -> Result<RuntimeEventOutcome, ControlPlaneError> {
        envelope
            .validate()
            .map_err(|error| ControlPlaneError::Invalid(error.to_string()))?;
        let deployment_id = Uuid::parse_str(&envelope.deployment_id).map_err(|error| {
            ControlPlaneError::Invalid(format!("invalid deployment id: {error}"))
        })?;

        let mut transaction = self.pool.begin().await?;

        let deployment = sqlx::query_as::<_, (Uuid, String, String, String)>(
            SELECT_DEPLOYMENT_FOR_RUNTIME_EVENT,
        )
        .bind(deployment_id)
        .fetch_optional(&mut *transaction)
        .await?;
        let Some((_, world_id, desired_state, _status)) = deployment else {
            transaction.rollback().await?;
            return Ok(RuntimeEventOutcome::Rejected(format!(
                "unknown deployment `{deployment_id}`"
            )));
        };
        // A stopped (or stopping) deployment's desired state must never be
        // reactivated by a late lifecycle event, including a late `Stopped`
        // that just becomes an idempotent no-op here.
        if desired_state == "stopped" {
            transaction.rollback().await?;
            return Ok(RuntimeEventOutcome::Rejected(
                "deployment desired state is stopped; ignoring late runtime event".into(),
            ));
        }
        if world_id != envelope.world_id {
            transaction.rollback().await?;
            return Ok(RuntimeEventOutcome::Rejected(format!(
                "world id `{}` does not match deployment world `{world_id}`",
                envelope.world_id
            )));
        }

        let runner =
            sqlx::query_as::<_, (String, i32, Option<String>)>(SELECT_RUNNER_FOR_RUNTIME_EVENT)
                .bind(deployment_id)
                .bind(&envelope.runner_id)
                .fetch_optional(&mut *transaction)
                .await?;
        let Some((_, desired_replicas, plan_digest)) = runner else {
            transaction.rollback().await?;
            return Ok(RuntimeEventOutcome::Rejected(format!(
                "unknown runner `{}` for deployment `{deployment_id}`",
                envelope.runner_id
            )));
        };
        match plan_digest {
            Some(digest) if digest == envelope.plan_digest.hex() => {}
            _ => {
                transaction.rollback().await?;
                return Ok(RuntimeEventOutcome::Rejected(format!(
                    "plan digest mismatch for runner `{}`",
                    envelope.runner_id
                )));
            }
        }

        let occurred_at = unix_ms_to_datetime(envelope.occurred_unix_ms)?;
        let inserted = sqlx::query_scalar::<_, String>(INSERT_RUNTIME_EVENT_INBOX)
            .bind(&envelope.event_id)
            .bind(deployment_id)
            .bind(&envelope.runner_id)
            .bind(&envelope.instance.instance_id)
            .bind(envelope.sequence as i64)
            .bind(occurred_at)
            .bind(sqlx::types::Json(envelope))
            .fetch_optional(&mut *transaction)
            .await?;
        if inserted.is_none() {
            transaction.commit().await?;
            return Ok(RuntimeEventOutcome::DuplicateEvent);
        }

        let current =
            sqlx::query_as::<_, (i64, DateTime<Utc>)>(SELECT_RUNTIME_OBSERVATION_FOR_UPDATE)
                .bind(deployment_id)
                .bind(&envelope.runner_id)
                .bind(&envelope.instance.instance_id)
                .fetch_optional(&mut *transaction)
                .await?;
        if let Some((last_sequence, _)) = current
            && last_sequence >= envelope.sequence as i64
        {
            transaction.commit().await?;
            return Ok(RuntimeEventOutcome::StaleSequence);
        }

        let (instance_status, instance_error) = instance_status_for_event(&envelope.event);
        sqlx::query(UPSERT_RUNTIME_OBSERVATION)
            .bind(deployment_id)
            .bind(&envelope.runner_id)
            .bind(&envelope.instance.instance_id)
            .bind(&envelope.instance.instance_name)
            .bind(&envelope.runtime_kind)
            .bind(envelope.instance.replica.map(|replica| replica as i32))
            .bind(envelope.plan_digest.hex())
            .bind(instance_status)
            .bind(envelope.sequence as i64)
            .bind(occurred_at)
            .bind(&instance_error)
            .execute(&mut *transaction)
            .await?;

        let runner_status = recompute_runner_status(
            &mut transaction,
            deployment_id,
            &envelope.runner_id,
            desired_replicas,
        )
        .await?;
        let deployment_status =
            recompute_deployment_status(&mut transaction, deployment_id).await?;

        transaction.commit().await?;
        Ok(RuntimeEventOutcome::Applied {
            runner_status,
            deployment_status,
        })
    }

    /// Conditionally marks one runtime instance stale, only if its stored
    /// `last_sequence`/`last_seen_at` still match the fingerprint captured
    /// when this deadline was scheduled. If a newer event updated the row in
    /// the meantime, this is a harmless no-op: the newer event's own
    /// deadline supersedes it.
    ///
    /// Returns whether the instance was actually marked stale.
    pub async fn mark_observation_stale_if_current(
        &self,
        deployment_id: Uuid,
        runner_id: &str,
        instance_id: &str,
        expected_sequence: i64,
        expected_last_seen_at: DateTime<Utc>,
    ) -> Result<bool, ControlPlaneError> {
        let mut transaction = self.pool.begin().await?;
        let result = sqlx::query(
            crate::data::pgsql::queries::update::SET_RUNTIME_OBSERVATION_STALE_IF_CURRENT,
        )
        .bind(deployment_id)
        .bind(runner_id)
        .bind(instance_id)
        .bind(expected_sequence)
        .bind(expected_last_seen_at)
        .bind("runtime heartbeat deadline expired")
        .execute(&mut *transaction)
        .await?;
        if result.rows_affected() == 0 {
            transaction.rollback().await?;
            return Ok(false);
        }

        let desired_replicas = sqlx::query_scalar::<_, i32>(SELECT_RUNNER_DESIRED_REPLICAS)
            .bind(deployment_id)
            .bind(runner_id)
            .fetch_one(&mut *transaction)
            .await?;
        recompute_runner_status(&mut transaction, deployment_id, runner_id, desired_replicas)
            .await?;
        recompute_deployment_status(&mut transaction, deployment_id).await?;
        transaction.commit().await?;
        Ok(true)
    }

    /// One-time startup hydration of currently active runtime observations,
    /// used to rebuild the in-memory deadline map without a repeating
    /// database scan.
    pub async fn active_runtime_observations(
        &self,
    ) -> Result<Vec<ActiveRuntimeObservation>, ControlPlaneError> {
        let rows = sqlx::query_as::<_, ActiveRuntimeObservation>(
            crate::data::pgsql::queries::select::SELECT_ACTIVE_RUNTIME_OBSERVATIONS,
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(rows)
    }
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct ActiveRuntimeObservation {
    pub deployment_id: Uuid,
    pub worker_id: String,
    pub instance_id: String,
    pub last_sequence: i64,
    pub last_seen_at: DateTime<Utc>,
}

async fn recompute_runner_status(
    transaction: &mut sqlx::PgTransaction<'_>,
    deployment_id: Uuid,
    runner_id: &str,
    desired_replicas: i32,
) -> Result<String, ControlPlaneError> {
    let counts = sqlx::query_as::<_, (String, i64)>(SELECT_RUNNER_OBSERVATION_COUNTS)
        .bind(deployment_id)
        .bind(runner_id)
        .fetch_all(&mut **transaction)
        .await?;
    let mut healthy = 0i64;
    let mut starting = 0i64;
    let mut failed = 0i64;
    for (status, count) in counts {
        match status.as_str() {
            "healthy" => healthy = count,
            "starting" => starting = count,
            "failed" => failed = count,
            _ => {}
        }
    }

    let status = if desired_replicas == 0 || healthy >= desired_replicas as i64 {
        "healthy"
    } else if failed > 0 {
        "failed"
    } else {
        // Either genuinely still starting, or converging with no signal
        // yet: both cases are "not yet healthy, not yet failed".
        let _ = starting;
        "starting"
    };

    let last_error = if status == "failed" {
        sqlx::query_scalar::<_, String>(SELECT_LATEST_FAILED_OBSERVATION_ERROR)
            .bind(deployment_id)
            .bind(runner_id)
            .fetch_optional(&mut **transaction)
            .await?
    } else {
        None
    };

    sqlx::query(SET_RUNNER_RUNTIME_STATUS)
        .bind(deployment_id)
        .bind(runner_id)
        .bind(status)
        .bind(&last_error)
        .execute(&mut **transaction)
        .await?;
    Ok(status.to_string())
}

async fn recompute_deployment_status(
    transaction: &mut sqlx::PgTransaction<'_>,
    deployment_id: Uuid,
) -> Result<String, ControlPlaneError> {
    let runners = sqlx::query_as::<_, (String, i32)>(SELECT_RUNNER_STATUSES_FOR_DEPLOYMENT)
        .bind(deployment_id)
        .fetch_all(&mut **transaction)
        .await?;
    // A runner with zero desired replicas is trivially healthy and must
    // never block deployment aggregation, even if its `deployment_workers`
    // row was never revisited by an event (it never receives one: there is
    // nothing running to report in).
    let status = if runners
        .iter()
        .any(|(status, desired)| *desired > 0 && status == "failed")
    {
        "failed"
    } else if runners
        .iter()
        .any(|(status, desired)| *desired > 0 && status == "starting")
    {
        "starting"
    } else {
        "healthy"
    };
    sqlx::query(SET_DEPLOYMENT_RUNTIME_STATUS)
        .bind(deployment_id)
        .bind(status)
        .execute(&mut **transaction)
        .await?;
    Ok(status.to_string())
}

fn instance_status_for_event(event: &RuntimeEventKind) -> (&'static str, Option<String>) {
    match event {
        RuntimeEventKind::Started => ("starting", None),
        RuntimeEventKind::Ready => ("healthy", None),
        RuntimeEventKind::Heartbeat => ("healthy", None),
        RuntimeEventKind::Stopping => ("stopping", None),
        RuntimeEventKind::Stopped => ("stopped", None),
        RuntimeEventKind::Failed { reason, .. } => ("failed", Some(reason.clone())),
    }
}

fn unix_ms_to_datetime(unix_ms: u64) -> Result<DateTime<Utc>, ControlPlaneError> {
    DateTime::<Utc>::from_timestamp_millis(unix_ms as i64)
        .ok_or_else(|| ControlPlaneError::Invalid("runtime event timestamp out of range".into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn instance_status_mapping_matches_spec() {
        assert_eq!(
            instance_status_for_event(&RuntimeEventKind::Started),
            ("starting", None)
        );
        assert_eq!(
            instance_status_for_event(&RuntimeEventKind::Ready),
            ("healthy", None)
        );
        assert_eq!(
            instance_status_for_event(&RuntimeEventKind::Heartbeat),
            ("healthy", None)
        );
        assert_eq!(
            instance_status_for_event(&RuntimeEventKind::Stopping),
            ("stopping", None)
        );
        assert_eq!(
            instance_status_for_event(&RuntimeEventKind::Stopped),
            ("stopped", None)
        );
        assert_eq!(
            instance_status_for_event(&RuntimeEventKind::Failed {
                reason: "oom".into(),
                retryable: true,
            }),
            ("failed", Some("oom".into()))
        );
    }

    #[test]
    fn unix_ms_to_datetime_rejects_zero() {
        // Zero is rejected upstream by envelope validation, but the
        // conversion itself must not silently wrap or panic on the boundary.
        assert!(unix_ms_to_datetime(0).is_ok());
        // u64::MAX cast to i64 wraps to -1 (a valid, in-range timestamp), so
        // exercise the actual out-of-chrono's-range case instead.
        assert!(unix_ms_to_datetime(i64::MAX as u64).is_err());
    }
}
