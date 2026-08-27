use sqlx::{PgTransaction, Row};
use valle_core::plans::TramPlan;

use crate::{
    data::pgsql::{postgres::PostgresRepository, sql},
    deploy::deploy_config::DeploymentPlan,
    proto::error::ControlPlaneError,
};

/// Stores the immutable runtime plan for each component bound to a system.
pub async fn activate_component_plans(
    transaction: &mut PgTransaction<'_>,
    deployment: &DeploymentPlan,
) -> Result<(), ControlPlaneError> {
    for tram in &deployment.trams {
        for binding in &tram.plan.bindings {
            sqlx::query(sql::UPSERT_ACTIVE_COMPONENT_PLAN)
                .bind(&tram.plan.system_id)
                .bind(binding.component_id.as_str())
                .bind(tram.object.digest().hex())
                .bind(sqlx::types::Json(&tram.plan))
                .execute(&mut **transaction)
                .await?;
        }
    }
    Ok(())
}

impl PostgresRepository {
    pub async fn resolve_active_component_plan(
        &self,
        system_id: &str,
        component_id: &str,
    ) -> Result<TramPlan, ControlPlaneError> {
        let row = sqlx::query(sql::SELECT_ACTIVE_COMPONENT_PLAN)
            .bind(system_id)
            .bind(component_id)
            .fetch_optional(&self.pool)
            .await?;
        let row = row.ok_or_else(|| {
            ControlPlaneError::Invalid(format!(
                "no active component plan for system `{system_id}` component `{component_id}`"
            ))
        })?;
        Ok(row.try_get::<sqlx::types::Json<TramPlan>, _>("plan")?.0)
    }
}
