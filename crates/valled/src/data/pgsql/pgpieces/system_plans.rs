use sqlx::{PgTransaction, Row};
use uuid::Uuid;
use valle_core::plans::{RuntimeLane, TramPlan};

use crate::{
    data::pgsql::{
        postgres::PostgresRepository,
        queries::{
            insert::UPSERT_ACTIVE_SYSTEM_PLAN,
            select::{
                SELECT_ACTIVE_DEPLOYMENT_FOR_SYSTEM, SELECT_ACTIVE_DEPLOYMENT_PLAN_FOR_WORLD,
                SELECT_ACTIVE_SYSTEM_PLAN,
            },
        },
    },
    proto::{deploy::DeploymentPlan, error::ControlPlaneError, security::NativeServiceRuntime},
};

/// Stores the immutable runner authority for each system bound to a world.
///
/// A pooled system runner names its schedulable systems in `plan.systems`.
/// A resident service runner has no system execution plans at all — its one
/// binding *is* the schedulable installation — so that binding is promoted
/// instead. Without it, a promoted service could never be scheduled.
pub async fn activate_system_plans(
    transaction: &mut PgTransaction<'_>,
    deployment: &DeploymentPlan,
) -> Result<(), ControlPlaneError> {
    for runner in &deployment.runners {
        let lane = runner
            .plan
            .runtime_lane()
            .map_err(|error| ControlPlaneError::Invalid(error.to_string()))?;
        let binding_ids = match lane {
            RuntimeLane::System => runner
                .plan
                .systems
                .iter()
                .map(|system| system.binding_id.as_str())
                .collect::<Vec<_>>(),
            RuntimeLane::Service => runner
                .plan
                .bindings
                .iter()
                .map(|binding| binding.id.as_str())
                .collect(),
        };
        for binding_id in binding_ids {
            sqlx::query(UPSERT_ACTIVE_SYSTEM_PLAN)
                .bind(&runner.plan.system_id)
                .bind(binding_id)
                .bind(runner.object.digest().hex())
                .bind(sqlx::types::Json(&runner.plan))
                .bind(deployment.deployment_id)
                .execute(&mut **transaction)
                .await?;
        }
    }
    Ok(())
}

/// The native service a promoted service binding runs, read from the exact
/// deployment revision that installed the binding's scheduling authority.
#[derive(Debug, Clone)]
pub struct ActiveNativeService {
    pub deployment_id: Uuid,
    pub runner_id: String,
    pub plan: TramPlan,
    pub native: NativeServiceRuntime,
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

    /// Resolves a service binding's native-service authority from the
    /// promoted deployment. This is the service lane's counterpart to
    /// `resolve_release`: there is no WASM component release to look up.
    pub async fn resolve_active_native_service(
        &self,
        world_id: &str,
        system_id: &str,
    ) -> Result<ActiveNativeService, ControlPlaneError> {
        let row = sqlx::query(SELECT_ACTIVE_DEPLOYMENT_FOR_SYSTEM)
            .bind(world_id)
            .bind(system_id)
            .fetch_optional(&self.pool)
            .await?
            .ok_or_else(|| {
                ControlPlaneError::Invalid(format!(
                    "no promoted deployment for world `{world_id}` system `{system_id}`"
                ))
            })?;
        let plan_digest: String = row.try_get("plan_digest")?;
        let deployment_id: Uuid = row.try_get("id")?;
        let deployment = row
            .try_get::<sqlx::types::Json<DeploymentPlan>, _>("deployment_plan")?
            .0;
        let runner = deployment
            .runners
            .iter()
            .find(|runner| {
                runner.object.digest().hex() == plan_digest
                    && runner.plan.binding(system_id).is_ok()
            })
            .ok_or_else(|| {
                ControlPlaneError::Invalid(format!(
                    "promoted deployment `{deployment_id}` has no runner for system `{system_id}`"
                ))
            })?;
        let binding = runner
            .plan
            .binding(system_id)
            .map_err(|error| ControlPlaneError::Invalid(error.to_string()))?;
        let native = runner
            .service
            .as_ref()
            .ok_or_else(|| {
                ControlPlaneError::Invalid(format!("system `{system_id}` is not a service runner"))
            })?
            .native_for(binding)
            .map_err(|error| ControlPlaneError::Invalid(error.to_string()))?
            .clone();
        Ok(ActiveNativeService {
            deployment_id,
            runner_id: runner.plan.tram_id.clone(),
            plan: runner.plan.clone(),
            native,
        })
    }

    pub async fn workspace_composition_plan(
        &self,
        space_id: &str,
        world_id: &str,
        deployment_id: Uuid,
        require_active: bool,
    ) -> Result<Option<DeploymentPlan>, ControlPlaneError> {
        let plan = sqlx::query_scalar::<_, Option<sqlx::types::Json<DeploymentPlan>>>(
            "SELECT d.deployment_plan FROM system_deployments d
             WHERE d.id = $1 AND d.tenant_id = $2 AND d.system_id = $3
             AND (NOT $4 OR (d.desired_state = 'running' AND d.activation_state = 'active'))
             AND EXISTS (SELECT 1 FROM composition_submissions cs
                 JOIN virlang_submissions s ON s.id = cs.submission_id
                 WHERE s.manifest_digest = d.manifest_digest AND cs.space_id = $2
                 AND cs.world_id = d.system_id)",
        )
        .bind(deployment_id)
        .bind(space_id)
        .bind(world_id)
        .bind(require_active)
        .fetch_optional(&self.pool)
        .await?;
        Ok(plan.flatten().map(|plan| plan.0))
    }

    /// Resolves the active deployment plan for a world, if one is currently active.
    pub async fn resolve_active_deployment_plan(
        &self,
        world_id: &str,
    ) -> Result<Option<DeploymentPlan>, ControlPlaneError> {
        let row = sqlx::query(SELECT_ACTIVE_DEPLOYMENT_PLAN_FOR_WORLD)
            .bind(world_id)
            .fetch_optional(&self.pool)
            .await?;
        let Some(row) = row else {
            return Ok(None);
        };
        let plan = row
            .try_get::<sqlx::types::Json<DeploymentPlan>, _>("deployment_plan")?
            .0;
        Ok(Some(plan))
    }
}
