use sqlx::{PgTransaction, Row};
use valle_core::plans::TramPlan;

use crate::{
    data::pgsql::{
        postgres::PostgresRepository,
        queries::{insert::UPSERT_ACTIVE_SYSTEM_PLAN, select::SELECT_ACTIVE_SYSTEM_PLAN},
    },
    proto::{deploy::DeploymentPlan, error::ControlPlaneError},
};

/// Stores the immutable runner authority for each system bound to a world.
pub async fn activate_system_plans(
    transaction: &mut PgTransaction<'_>,
    deployment: &DeploymentPlan,
) -> Result<(), ControlPlaneError> {
    for runner in &deployment.runners {
        for system in &runner.plan.systems {
            sqlx::query(UPSERT_ACTIVE_SYSTEM_PLAN)
                .bind(&runner.plan.system_id)
                .bind(&system.binding_id)
                .bind(runner.object.digest().hex())
                .bind(sqlx::types::Json(&runner.plan))
                .bind(deployment.deployment_id)
                .execute(&mut **transaction)
                .await?;
        }
    }
    Ok(())
}

impl PostgresRepository {
    pub async fn resolve_active_system_plan(
        &self,
        world_id: &str,
        system_id: &str,
    ) -> Result<TramPlan, ControlPlaneError> {
        let row = sqlx::query(SELECT_ACTIVE_SYSTEM_PLAN)
            .bind(world_id)
            .bind(system_id)
            .fetch_optional(&self.pool)
            .await?;
        let row = row.ok_or_else(|| {
            ControlPlaneError::Invalid(format!(
                "no active plan for world `{world_id}` system `{system_id}`"
            ))
        })?;
        Ok(row.try_get::<sqlx::types::Json<TramPlan>, _>("plan")?.0)
    }
}
