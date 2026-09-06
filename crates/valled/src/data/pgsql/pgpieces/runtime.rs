//! Persistence for what a runtime actuator actually created.
//!
//! `deployment_workers` rows are inserted as `planned` when a manifest is
//! activated. This is where they stop being aspirational: after actuation the
//! runner is recorded `healthy` or `failed`, with the failure reason attached,
//! and the instances backing it are recorded (or cleared, when it failed).

use uuid::Uuid;

use crate::{
    data::pgsql::{
        postgres::PostgresRepository,
        queries::{
            insert::INSERT_RUNTIME_INSTANCE,
            update::{
                DELETE_RUNTIME_INSTANCES, SET_DEPLOYMENT_RUNTIME_STATUS, SET_RUNNER_RUNTIME_STATUS,
            },
        },
    },
    deploy::runtime::RunnerOutcome,
    proto::error::ControlPlaneError,
};

impl PostgresRepository {
    pub async fn record_deployment_runtime_status(
        &self,
        deployment_id: Uuid,
        status: &str,
    ) -> Result<(), ControlPlaneError> {
        let result = sqlx::query(SET_DEPLOYMENT_RUNTIME_STATUS)
            .bind(deployment_id)
            .bind(status)
            .execute(&self.pool)
            .await?;
        if result.rows_affected() != 1 {
            return Err(ControlPlaneError::Invalid(format!(
                "deployment `{deployment_id}` does not exist"
            )));
        }
        Ok(())
    }

    /// Records one runner's actuation result and its instances atomically.
    ///
    /// Status and instances move together on purpose: a runner marked healthy
    /// while its instance rows are stale would make `valled status` lie about
    /// what is running.
    pub async fn record_runner_outcome(
        &self,
        deployment_id: Uuid,
        runtime_kind: &str,
        outcome: &RunnerOutcome,
    ) -> Result<(), ControlPlaneError> {
        let mut transaction = self.pool.begin().await?;

        sqlx::query(SET_RUNNER_RUNTIME_STATUS)
            .bind(deployment_id)
            .bind(&outcome.runner_id)
            .bind(outcome.health.status())
            .bind(outcome.health.reason())
            .execute(&mut *transaction)
            .await?;

        // A failed runner is torn down by the actuator, so its instance rows
        // must not survive; a healthy one replaces whatever was there before.
        sqlx::query(DELETE_RUNTIME_INSTANCES)
            .bind(deployment_id)
            .bind(&outcome.runner_id)
            .execute(&mut *transaction)
            .await?;

        for instance in &outcome.instances {
            sqlx::query(INSERT_RUNTIME_INSTANCE)
                .bind(deployment_id)
                .bind(&outcome.runner_id)
                .bind(instance.replica as i32)
                .bind(runtime_kind)
                .bind(&instance.instance_id)
                .bind(&instance.instance_name)
                .execute(&mut *transaction)
                .await?;
        }

        transaction.commit().await?;
        Ok(())
    }
}
