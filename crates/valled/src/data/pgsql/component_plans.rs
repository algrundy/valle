use sqlx::{PgTransaction, Row};
use valle_core::plans::TramPlan;

use crate::{
    data::pgsql::{postgres::PostgresRepository, sql},
    deploy::deploy_config::DeploymentPlan,
    proto::error::ControlPlaneError,
};

/// Stores the immutable runner and ECS authority for each system bound to a world.
pub async fn activate_system_plans(
    transaction: &mut PgTransaction<'_>,
    deployment: &DeploymentPlan,
) -> Result<(), ControlPlaneError> {
    for runner in &deployment.runners {
        for system in &runner.plan.ecs_systems {
            sqlx::query(sql::UPSERT_ACTIVE_ECS_SYSTEM_PLAN)
                .bind(&runner.plan.system_id)
                .bind(&system.binding_id)
                .bind(runner.object.digest().hex())
                .bind(sqlx::types::Json(&runner.plan))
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
        let row = sqlx::query(sql::SELECT_ACTIVE_ECS_SYSTEM_PLAN)
            .bind(world_id)
            .bind(system_id)
            .fetch_optional(&self.pool)
            .await?;
        let row = row.ok_or_else(|| {
            ControlPlaneError::Invalid(format!(
                "no active ECS plan for world `{world_id}` system `{system_id}`"
            ))
        })?;
        Ok(row.try_get::<sqlx::types::Json<TramPlan>, _>("plan")?.0)
    }
}
