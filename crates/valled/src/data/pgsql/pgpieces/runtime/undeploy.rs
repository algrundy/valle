use uuid::Uuid;

use super::proto::{DeploymentRow, ReconciledDeployment, UndeployRequest};
use crate::{
    data::pgsql::{
        postgres::PostgresRepository,
        queries::{
            select::{
                COUNT_RUNNING_DEPLOYMENTS_FOR_WORLD, COUNT_UNFINISHED_DEPLOYMENTS_FOR_WORLD,
                SELECT_ACTIVE_DEPLOYMENTS, SELECT_DEPLOYMENT_STATE,
            },
            update::{
                DELETE_DEPLOYMENT_RUNTIME_INSTANCES, DELETE_WORLD_ACTIVE_SYSTEM_PLANS,
                FINISH_ABORT_CANDIDATE_DEPLOYMENT, FINISH_UNDEPLOY_DEPLOYMENT,
                RECORD_ABORT_CLEANUP_FAILURE, RECORD_UNDEPLOY_FAILURE, REQUEST_UNDEPLOY_DEPLOYMENT,
                REQUEST_UNDEPLOY_WORLD, STOP_DEPLOYMENT_WORKERS,
            },
        },
    },
    deploy::runtime::{RuntimeActuator, RuntimeCleanup},
    proto::error::ControlPlaneError,
};

impl PostgresRepository {
    /// Atomically records stop intent for a world in PostgreSQL: sets desired_state
    /// to 'stopped', status to 'stopping', records stop_requested_at, clears any
    /// previous runtime error, and drops active system plans so no new work can
    /// be scheduled. Runtime instances remain intact until cleanup completes.
    pub async fn request_undeploy_world(
        &self,
        world_id: &str,
    ) -> Result<UndeployRequest, ControlPlaneError> {
        let mut transaction = self.pool.begin().await?;

        let requested = sqlx::query_scalar::<_, Uuid>(REQUEST_UNDEPLOY_WORLD)
            .bind(world_id)
            .fetch_all(&mut *transaction)
            .await?;

        let remaining: i64 = sqlx::query_scalar(COUNT_UNFINISHED_DEPLOYMENTS_FOR_WORLD)
            .bind(world_id)
            .fetch_one(&mut *transaction)
            .await?;

        sqlx::query(DELETE_WORLD_ACTIVE_SYSTEM_PLANS)
            .bind(world_id)
            .execute(&mut *transaction)
            .await?;

        transaction.commit().await?;

        let status = if requested.is_empty() && remaining == 0 {
            "stopped".to_string()
        } else {
            "stopping".to_string()
        };

        Ok(UndeployRequest {
            world_id: Some(world_id.to_string()),
            deployment_id: None,
            status,
            deployments_requested: requested.len(),
        })
    }

    /// Atomically records stop intent for a specific deployment in PostgreSQL: sets
    /// desired_state to 'stopped', status to 'stopping', records stop_requested_at,
    /// clears previous error, and deletes active system plans if no other active
    /// deployment remains for its world. Runtime instances remain intact until cleanup.
    pub async fn request_undeploy_deployment(
        &self,
        deployment_id: Uuid,
    ) -> Result<UndeployRequest, ControlPlaneError> {
        self.request_undeploy_scoped(deployment_id, None)
            .await?
            .ok_or_else(|| {
                ControlPlaneError::Invalid(format!("deployment `{deployment_id}` does not exist"))
            })
    }

    /// The local composer can stop only a deployment owned by its selected space.
    pub async fn request_workspace_undeploy(
        &self,
        space_id: &str,
        deployment_id: Uuid,
    ) -> Result<Option<UndeployRequest>, ControlPlaneError> {
        self.request_undeploy_scoped(deployment_id, Some(space_id))
            .await
    }

    async fn request_undeploy_scoped(
        &self,
        deployment_id: Uuid,
        space_id: Option<&str>,
    ) -> Result<Option<UndeployRequest>, ControlPlaneError> {
        let mut transaction = self.pool.begin().await?;

        if let Some(space) = space_id {
            let state: Option<(String, chrono::DateTime<chrono::Utc>)> = sqlx::query_as(
                "SELECT activation_state, created_at FROM system_deployments WHERE id = $1 AND tenant_id = $2 FOR UPDATE",
            )
            .bind(deployment_id)
            .bind(space)
            .fetch_optional(&mut *transaction)
            .await?;
            match state {
                None => return Ok(None),
                Some((activation, created_at))
                    if activation == "candidate"
                        && !crate::proto::domain::retirable(&activation, created_at, chrono::Utc::now()) =>
                {
                    return Err(ControlPlaneError::Invalid(
                        "Wait for this deployment to finish starting.".into(),
                    ));
                }
                Some(_) => {}
            }
        }

        let row = sqlx::query_as::<_, (Uuid, String)>(REQUEST_UNDEPLOY_DEPLOYMENT)
            .bind(deployment_id)
            .fetch_optional(&mut *transaction)
            .await?;

        let (deployments_requested, world_id, status) = match row {
            Some((_, wid)) => {
                let remaining: i64 = sqlx::query_scalar(COUNT_RUNNING_DEPLOYMENTS_FOR_WORLD)
                    .bind(&wid)
                    .fetch_one(&mut *transaction)
                    .await?;
                if remaining == 0 {
                    sqlx::query(DELETE_WORLD_ACTIVE_SYSTEM_PLANS)
                        .bind(&wid)
                        .execute(&mut *transaction)
                        .await?;
                }
                (1, Some(wid), "stopping".to_string())
            }
            None => {
                let existing = sqlx::query_as::<_, (Uuid, String, String, String, Option<String>)>(
                    SELECT_DEPLOYMENT_STATE,
                )
                .bind(deployment_id)
                .fetch_optional(&mut *transaction)
                .await?;
                match existing {
                    Some((_, wid, _, status, _)) => (0, Some(wid), status),
                    None => return Ok(None),
                }
            }
        };

        transaction.commit().await?;

        Ok(Some(UndeployRequest {
            world_id,
            deployment_id: Some(deployment_id),
            status,
            deployments_requested,
        }))
    }

    /// Atomically finalizes undeploy after runtime cleanup succeeds: marks deployment
    /// workers stopped, clears runtime instance records, sets deployment status to
    /// stopped, records stopped_at, and clears any runtime error.
    pub(crate) async fn finish_runtime_cleanup(
        &self,
        deployment_id: Uuid,
        failed_candidate: bool,
    ) -> Result<(), ControlPlaneError> {
        let mut transaction = self.pool.begin().await?;

        sqlx::query(STOP_DEPLOYMENT_WORKERS)
            .bind(deployment_id)
            .execute(&mut *transaction)
            .await?;

        sqlx::query(DELETE_DEPLOYMENT_RUNTIME_INSTANCES)
            .bind(deployment_id)
            .execute(&mut *transaction)
            .await?;

        // Aborted candidates remain failed history after cleanup; successful
        // cleanup must never erase the activation failure or require stopping.
        let query = if failed_candidate {
            FINISH_ABORT_CANDIDATE_DEPLOYMENT
        } else {
            FINISH_UNDEPLOY_DEPLOYMENT
        };
        let finished = sqlx::query(query)
            .bind(deployment_id)
            .execute(&mut *transaction)
            .await?;
        if finished.rows_affected() != 1 {
            return Err(ControlPlaneError::Invalid(format!(
                "deployment `{deployment_id}` is not awaiting runtime cleanup"
            )));
        }

        transaction.commit().await?;
        Ok(())
    }

    /// Records a cleanup failure on a stopping deployment, preserving status as
    /// 'stopping' and saving the error message so the next reconciliation pass retries.
    pub(crate) async fn record_undeploy_failure(
        &self,
        deployment_id: Uuid,
        error: &str,
    ) -> Result<(), ControlPlaneError> {
        sqlx::query(RECORD_UNDEPLOY_FAILURE)
            .bind(deployment_id)
            .bind(error)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// Direct, non-scanning cleanup for the explicit undeploy path: only
    /// touches deployments already marked `desired_state = 'stopped'`
    /// (i.e. those actually awaiting runtime cleanup), instead of probing
    /// every running instance the way [`Self::reconcile_runtime`] does. This
    /// is what lets undeploy invoke the concrete actuator's cleanup
    /// operation directly rather than waiting on the periodic reconciler.
    pub async fn cleanup_undeploy(
        &self,
        actuator: &dyn RuntimeActuator,
        world_id: Option<&str>,
        deployment_id: Option<Uuid>,
    ) -> Result<Vec<ReconciledDeployment>, ControlPlaneError> {
        let deployments = sqlx::query_as::<_, DeploymentRow>(SELECT_ACTIVE_DEPLOYMENTS)
            .bind(world_id)
            .bind(deployment_id)
            .fetch_all(&self.pool)
            .await?;

        let mut reports = Vec::new();
        for deployment in deployments {
            if deployment.desired_state != "stopped" {
                continue;
            }
            reports.push(
                self.stopping_deployment_report(actuator, deployment)
                    .await?,
            );
        }
        Ok(reports)
    }

    /// Cleans up (or reports on) one deployment whose `desired_state` is
    /// already `stopped`. Shared by [`Self::reconcile_runtime`] and
    /// [`Self::cleanup_undeploy`] so both paths apply exactly the same
    /// idempotent cleanup semantics.
    pub(crate) async fn stopping_deployment_report(
        &self,
        actuator: &dyn RuntimeActuator,
        deployment: DeploymentRow,
    ) -> Result<ReconciledDeployment, ControlPlaneError> {
        if deployment.status == "stopped" {
            return Ok(ReconciledDeployment {
                deployment_id: deployment.id,
                world_id: deployment.system_id,
                desired_state: deployment.desired_state,
                status: "stopped".into(),
                cleanup: Some(RuntimeCleanup::default()),
                last_error: None,
                runners: Vec::new(),
            });
        }

        let cleanup_result = if let Some(sqlx::types::Json(plan)) = &deployment.deployment_plan {
            actuator.cleanup(plan).await
        } else {
            Err(anyhow::anyhow!(
                "deployment {} has no stored plan; refusing ambiguous runtime cleanup",
                deployment.id
            ))
        };

        match cleanup_result {
            Ok(cleanup) => {
                let failed_candidate = deployment.status == "failed";
                self.finish_runtime_cleanup(deployment.id, failed_candidate)
                    .await?;
                Ok(ReconciledDeployment {
                    deployment_id: deployment.id,
                    world_id: deployment.system_id,
                    desired_state: deployment.desired_state,
                    status: if failed_candidate {
                        "failed"
                    } else {
                        "stopped"
                    }
                    .into(),
                    cleanup: Some(cleanup),
                    last_error: if failed_candidate {
                        deployment.runtime_error
                    } else {
                        None
                    },
                    runners: Vec::new(),
                })
            }
            Err(error) => {
                let err_str = error.to_string();
                tracing::warn!(
                    deployment_id = %deployment.id,
                    error = %err_str,
                    "failed to clean up stopping deployment runtime resources"
                );
                let failed_candidate = deployment.status == "failed";
                if failed_candidate {
                    sqlx::query(RECORD_ABORT_CLEANUP_FAILURE)
                        .bind(deployment.id)
                        .bind(&err_str)
                        .execute(&self.pool)
                        .await?;
                } else {
                    self.record_undeploy_failure(deployment.id, &err_str)
                        .await?;
                }
                Ok(ReconciledDeployment {
                    deployment_id: deployment.id,
                    world_id: deployment.system_id,
                    desired_state: deployment.desired_state,
                    status: if failed_candidate {
                        "failed"
                    } else {
                        "stopping"
                    }
                    .into(),
                    cleanup: None,
                    last_error: Some(err_str),
                    runners: Vec::new(),
                })
            }
        }
    }
}
