use chrono::{DateTime, Utc};
use uuid::Uuid;
use valle_core::runtime_status::RuntimeEventEnvelope;

use super::{
    aux::{
        instance_status_for_event, recompute_deployment_status, recompute_runner_status,
        unix_ms_to_datetime,
    },
    proto::{ActiveRuntimeObservation, RuntimeEventOutcome},
};
use crate::{
    data::pgsql::{
        postgres::PostgresRepository,
        queries::{
            insert::{INSERT_RUNTIME_EVENT_INBOX, UPSERT_RUNTIME_OBSERVATION},
            select::{
                SELECT_ACTIVE_RUNTIME_OBSERVATIONS, SELECT_DEPLOYMENT_FOR_RUNTIME_EVENT,
                SELECT_RUNNER_DESIRED_REPLICAS, SELECT_RUNNER_FOR_RUNTIME_EVENT,
                SELECT_RUNTIME_OBSERVATION_FOR_UPDATE,
            },
            update::SET_RUNTIME_OBSERVATION_STALE_IF_CURRENT,
        },
    },
    proto::error::ControlPlaneError,
};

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
        let result = sqlx::query(SET_RUNTIME_OBSERVATION_STALE_IF_CURRENT)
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
        let rows =
            sqlx::query_as::<_, ActiveRuntimeObservation>(SELECT_ACTIVE_RUNTIME_OBSERVATIONS)
                .fetch_all(&self.pool)
                .await?;
        Ok(rows)
    }
}
