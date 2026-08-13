use sqlx::{PgTransaction, Row};
use virgil_core::plans::LanePlan;

use crate::{
    data::pgsql::{postgres::PostgresRepository, sql},
    deploy::deploy_config::DeploymentReceipt,
    proto::error::ControlPlaneError,
};

/// Persists each lane's exact compiled plan as the active authority for its
/// `(subsystem_id, lane_id)`. Scheduling later resolves against this state
/// rather than trusting anything a caller supplies.
pub async fn activate_lane_plans(
    transaction: &mut PgTransaction<'_>,
    receipt: &DeploymentReceipt,
) -> Result<(), ControlPlaneError> {
    for entry in &receipt.lane_plans {
        sqlx::query(sql::UPSERT_ACTIVE_LANE_PLAN)
            .bind(&entry.plan.subsystem_id)
            .bind(&entry.plan.lane_id)
            .bind(&entry.plan_digest)
            .bind(sqlx::types::Json(&entry.plan))
            .execute(&mut **transaction)
            .await?;
    }
    Ok(())
}

impl PostgresRepository {
    pub async fn resolve_active_lane_plan(
        &self,
        subsystem_id: &str,
        lane_id: &str,
    ) -> Result<LanePlan, ControlPlaneError> {
        let row = sqlx::query(sql::SELECT_ACTIVE_LANE_PLAN)
            .bind(subsystem_id)
            .bind(lane_id)
            .fetch_optional(&self.pool)
            .await?;
        let row = row.ok_or_else(|| {
            ControlPlaneError::Invalid(format!(
                "no active lane plan for subsystem `{subsystem_id}` lane `{lane_id}`"
            ))
        })?;
        Ok(row.try_get::<sqlx::types::Json<LanePlan>, _>("plan")?.0)
    }
}
