//! Persistence for what a runtime actuator actually created.
//!
//! `deployment_workers` rows are inserted as `planned` when a manifest is
//! activated. This is where they stop being aspirational: after actuation the
//! runner is recorded `healthy` or `failed`, with the failure reason attached,
//! and the instances backing it are recorded (or cleared, when it failed).

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{
    data::pgsql::{
        postgres::PostgresRepository,
        queries::{
            insert::INSERT_RUNTIME_INSTANCE,
            select::{
                COUNT_ACTIVE_DEPLOYMENTS_FOR_WORLD, SELECT_ACTIVE_DEPLOYMENTS,
                SELECT_DEPLOYMENT_WORKERS_FOR_RECONCILE,
            },
            update::{
                DELETE_DEPLOYMENT_RUNTIME_INSTANCES, DELETE_RUNTIME_INSTANCE_REPLICA,
                DELETE_RUNTIME_INSTANCES, DELETE_WORLD_ACTIVE_SYSTEM_PLANS,
                SET_DEPLOYMENT_RUNTIME_STATUS, SET_RUNNER_RUNTIME_STATUS, STOP_DEPLOYMENT,
                STOP_DEPLOYMENT_WORKERS, STOP_WORLD_DEPLOYMENTS,
            },
        },
    },
    deploy::runtime::{ExpectedInstance, InstanceProbe, RunnerOutcome, RuntimeActuator},
    proto::{deploy::DeploymentPlan, error::ControlPlaneError},
};

/// Summary of stopping a world or deployment.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UndeployReport {
    pub world_id: Option<String>,
    pub deployment_id: Option<Uuid>,
    pub status: String,
    pub deployments_stopped: usize,
    pub instances_removed: usize,
}

/// Summary of a runtime reconciliation pass.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReconcileReport {
    pub reconciled_deployments: usize,
    pub healthy_instances: usize,
    pub pending_instances: usize,
    pub failed_instances: usize,
    pub deployments: Vec<ReconciledDeployment>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReconciledDeployment {
    pub deployment_id: Uuid,
    pub world_id: String,
    pub status: String,
    pub runners: Vec<ReconciledRunner>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReconciledRunner {
    pub runner_id: String,
    pub status: String,
    pub desired_replicas: u32,
    pub healthy_replicas: u32,
    pub last_error: Option<String>,
}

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

    /// Stops all deployments for a world in PostgreSQL: marks deployments and
    /// workers stopped, clears runtime instance records, and deletes active
    /// ECS system plans so work can no longer be scheduled against it.
    pub async fn undeploy_world(
        &self,
        world_id: &str,
    ) -> Result<UndeployReport, ControlPlaneError> {
        let mut transaction = self.pool.begin().await?;

        let stopped_deployments = sqlx::query_scalar::<_, Uuid>(STOP_WORLD_DEPLOYMENTS)
            .bind(world_id)
            .fetch_all(&mut *transaction)
            .await?;

        let mut instances_removed = 0;
        for deployment_id in &stopped_deployments {
            sqlx::query(STOP_DEPLOYMENT_WORKERS)
                .bind(deployment_id)
                .execute(&mut *transaction)
                .await?;

            let deleted = sqlx::query(DELETE_DEPLOYMENT_RUNTIME_INSTANCES)
                .bind(deployment_id)
                .execute(&mut *transaction)
                .await?;
            instances_removed += deleted.rows_affected() as usize;
        }

        sqlx::query(DELETE_WORLD_ACTIVE_SYSTEM_PLANS)
            .bind(world_id)
            .execute(&mut *transaction)
            .await?;

        transaction.commit().await?;

        Ok(UndeployReport {
            world_id: Some(world_id.to_string()),
            deployment_id: None,
            status: "stopped".into(),
            deployments_stopped: stopped_deployments.len(),
            instances_removed,
        })
    }

    /// Stops one specific deployment in PostgreSQL: marks it and its workers
    /// stopped, clears runtime instance records, and deletes active ECS system
    /// plans if no other active deployment remains for its world.
    pub async fn undeploy_deployment(
        &self,
        deployment_id: Uuid,
    ) -> Result<UndeployReport, ControlPlaneError> {
        let mut transaction = self.pool.begin().await?;

        let world_row = sqlx::query_as::<_, (Uuid, String)>(STOP_DEPLOYMENT)
            .bind(deployment_id)
            .fetch_optional(&mut *transaction)
            .await?;

        let (deployments_stopped, world_id) = match world_row {
            Some((_, world_id)) => (1, Some(world_id)),
            None => (0, None),
        };

        sqlx::query(STOP_DEPLOYMENT_WORKERS)
            .bind(deployment_id)
            .execute(&mut *transaction)
            .await?;

        let deleted = sqlx::query(DELETE_DEPLOYMENT_RUNTIME_INSTANCES)
            .bind(deployment_id)
            .execute(&mut *transaction)
            .await?;
        let instances_removed = deleted.rows_affected() as usize;

        if let Some(ref wid) = world_id {
            let remaining: i64 = sqlx::query_scalar(COUNT_ACTIVE_DEPLOYMENTS_FOR_WORLD)
                .bind(wid)
                .fetch_one(&mut *transaction)
                .await?;
            if remaining == 0 {
                sqlx::query(DELETE_WORLD_ACTIVE_SYSTEM_PLANS)
                    .bind(wid)
                    .execute(&mut *transaction)
                    .await?;
            }
        }

        transaction.commit().await?;

        Ok(UndeployReport {
            world_id,
            deployment_id: Some(deployment_id),
            status: "stopped".into(),
            deployments_stopped,
            instances_removed,
        })
    }

    /// Reconciles live container states against recorded PostgreSQL state.
    ///
    /// Probes each expected replica of non-stopped deployments. If a container
    /// was manually deleted or died, its runtime instance row is removed and
    /// its worker/deployment is updated to `failed` with the exact probe failure
    /// in `last_error`.
    pub async fn reconcile_runtime(
        &self,
        actuator: &dyn RuntimeActuator,
        world_id: Option<&str>,
        deployment_id: Option<Uuid>,
    ) -> Result<ReconcileReport, ControlPlaneError> {
        #[derive(sqlx::FromRow)]
        struct DeploymentRow {
            id: Uuid,
            system_id: String,
            status: String,
            deployment_plan: Option<sqlx::types::Json<DeploymentPlan>>,
            #[allow(dead_code)]
            created_at: DateTime<Utc>,
        }

        #[derive(sqlx::FromRow)]
        struct WorkerRow {
            #[allow(dead_code)]
            deployment_id: Uuid,
            worker_id: String,
            desired_replicas: i32,
            plan_digest: Option<String>,
            status: String,
            last_error: Option<String>,
        }

        let deployments = sqlx::query_as::<_, DeploymentRow>(SELECT_ACTIVE_DEPLOYMENTS)
            .bind(world_id)
            .bind(deployment_id)
            .fetch_all(&self.pool)
            .await?;

        let mut reconciled_deployments = Vec::new();
        let mut total_healthy = 0;
        let mut total_pending = 0;
        let mut total_failed = 0;

        for deployment in deployments {
            let mut deployment_healthy = 0;
            let mut deployment_pending = 0;
            let mut deployment_failed = 0;
            let workers = sqlx::query_as::<_, WorkerRow>(SELECT_DEPLOYMENT_WORKERS_FOR_RECONCILE)
                .bind(deployment.id)
                .fetch_all(&self.pool)
                .await?;

            let expected_names = workers
                .iter()
                .flat_map(|worker| {
                    (0..worker.desired_replicas.max(0) as u32).map(|replica| {
                        actuator.instance_name(&deployment.system_id, &worker.worker_id, replica)
                    })
                })
                .collect::<Vec<_>>();
            actuator
                .prune_unexpected(deployment.id, &expected_names)
                .await
                .map_err(|error| {
                    ControlPlaneError::Internal(anyhow::anyhow!(
                        "failed to prune deployment {} runtime drift: {error}",
                        deployment.id
                    ))
                })?;

            let mut all_workers_healthy = true;
            let mut any_worker_pending = false;
            let mut runner_reports = Vec::new();

            for worker in workers {
                let desired = worker.desired_replicas.max(0) as u32;
                let mut healthy_replicas = 0;
                let mut worker_error = None;
                let mut worker_pending = false;

                for replica in 0..desired {
                    let expected = ExpectedInstance {
                        deployment_id: deployment.id,
                        world_id: deployment.system_id.clone(),
                        runner_id: worker.worker_id.clone(),
                        replica,
                        plan_digest: worker.plan_digest.clone(),
                    };
                    let instance_name = actuator.instance_name(
                        &expected.world_id,
                        &expected.runner_id,
                        expected.replica,
                    );
                    let probe = actuator.probe_instance(&expected).await.map_err(|e| {
                        ControlPlaneError::Internal(anyhow::anyhow!(
                            "failed to probe {instance_name}: {e}"
                        ))
                    })?;

                    match probe {
                        InstanceProbe::Healthy {
                            instance_id,
                            instance_name,
                        } => {
                            healthy_replicas += 1;
                            deployment_healthy += 1;
                            sqlx::query(INSERT_RUNTIME_INSTANCE)
                                .bind(deployment.id)
                                .bind(&worker.worker_id)
                                .bind(replica as i32)
                                .bind(actuator.kind())
                                .bind(&instance_id)
                                .bind(&instance_name)
                                .execute(&self.pool)
                                .await?;
                        }
                        InstanceProbe::Pending {
                            instance_id,
                            instance_name,
                        } => {
                            sqlx::query(INSERT_RUNTIME_INSTANCE)
                                .bind(deployment.id)
                                .bind(&worker.worker_id)
                                .bind(replica as i32)
                                .bind(actuator.kind())
                                .bind(&instance_id)
                                .bind(&instance_name)
                                .execute(&self.pool)
                                .await?;
                            deployment_pending += 1;
                            worker_pending = true;
                            if worker_error.is_none() {
                                worker_error =
                                    Some(format!("instance `{instance_name}` is starting"));
                            }
                        }
                        InstanceProbe::Failed {
                            instance_name,
                            reason,
                        } => {
                            deployment_failed += 1;
                            sqlx::query(DELETE_RUNTIME_INSTANCE_REPLICA)
                                .bind(deployment.id)
                                .bind(&worker.worker_id)
                                .bind(replica as i32)
                                .execute(&self.pool)
                                .await?;
                            if worker_error.is_none() {
                                worker_error = Some(format!(
                                    "instance `{instance_name}` probe failed: {reason}"
                                ));
                            }
                        }
                    }
                }

                let (new_worker_status, final_error) = if healthy_replicas == desired && desired > 0
                {
                    ("healthy", None)
                } else if desired == 0 {
                    ("healthy", None)
                } else if worker_pending {
                    all_workers_healthy = false;
                    any_worker_pending = true;
                    ("starting", worker_error)
                } else {
                    all_workers_healthy = false;
                    let err = worker_error.unwrap_or_else(|| {
                        format!(
                            "insufficient replicas: expected {desired}, found {healthy_replicas}"
                        )
                    });
                    ("failed", Some(err))
                };

                if worker.status != new_worker_status || worker.last_error != final_error {
                    sqlx::query(SET_RUNNER_RUNTIME_STATUS)
                        .bind(deployment.id)
                        .bind(&worker.worker_id)
                        .bind(new_worker_status)
                        .bind(&final_error)
                        .execute(&self.pool)
                        .await?;
                }

                runner_reports.push(ReconciledRunner {
                    runner_id: worker.worker_id,
                    status: new_worker_status.into(),
                    desired_replicas: desired,
                    healthy_replicas,
                    last_error: final_error,
                });
            }

            let mut new_deployment_status = if all_workers_healthy && !runner_reports.is_empty() {
                "healthy"
            } else if any_worker_pending {
                "starting"
            } else {
                "failed"
            };

            // A probe pass first records exactly what was observed. If the
            // deployment drifted and its immutable plan is available, apply
            // that plan again. Docker's apply operation replaces the world's
            // managed containers, so this converges missing, unhealthy,
            // stale-plan, and partial-replica states in one bounded action.
            if new_deployment_status == "failed"
                && let Some(sqlx::types::Json(plan)) = deployment.deployment_plan.as_ref()
            {
                let repair = async {
                    actuator.ensure_topology(plan).await?;
                    actuator.apply(plan).await
                }
                .await;

                match repair {
                    Ok(outcomes) if !outcomes.is_empty() => {
                        let desired_by_runner = runner_reports
                            .iter()
                            .map(|runner| (runner.runner_id.clone(), runner.desired_replicas))
                            .collect::<std::collections::BTreeMap<_, _>>();
                        for outcome in &outcomes {
                            self.record_runner_outcome(deployment.id, actuator.kind(), outcome)
                                .await?;
                        }
                        let repaired_healthy = outcomes
                            .iter()
                            .all(|outcome| outcome.health.status() == "healthy");
                        new_deployment_status = if repaired_healthy {
                            "healthy"
                        } else {
                            "failed"
                        };
                        deployment_healthy = outcomes
                            .iter()
                            .filter(|outcome| outcome.health.status() == "healthy")
                            .map(|outcome| outcome.instances.len())
                            .sum();
                        deployment_pending = 0;
                        deployment_failed = outcomes
                            .iter()
                            .filter(|outcome| outcome.health.status() != "healthy")
                            .count();
                        runner_reports = outcomes
                            .into_iter()
                            .map(|outcome| {
                                let desired_replicas = desired_by_runner
                                    .get(&outcome.runner_id)
                                    .copied()
                                    .unwrap_or(outcome.instances.len() as u32);
                                ReconciledRunner {
                                    runner_id: outcome.runner_id,
                                    status: outcome.health.status().into(),
                                    desired_replicas,
                                    healthy_replicas: if outcome.health.status() == "healthy" {
                                        outcome.instances.len() as u32
                                    } else {
                                        0
                                    },
                                    last_error: outcome.health.reason().map(str::to_owned),
                                }
                            })
                            .collect();
                    }
                    Ok(_) => {
                        new_deployment_status = "failed";
                    }
                    Err(error) => {
                        new_deployment_status = "failed";
                        if let Some(runner) = runner_reports.first_mut() {
                            runner.last_error = Some(format!("runtime repair failed: {error}"));
                            sqlx::query(SET_RUNNER_RUNTIME_STATUS)
                                .bind(deployment.id)
                                .bind(&runner.runner_id)
                                .bind("failed")
                                .bind(&runner.last_error)
                                .execute(&self.pool)
                                .await?;
                        }
                    }
                }
            }

            total_healthy += deployment_healthy;
            total_pending += deployment_pending;
            total_failed += deployment_failed;

            if deployment.status != new_deployment_status {
                sqlx::query(SET_DEPLOYMENT_RUNTIME_STATUS)
                    .bind(deployment.id)
                    .bind(new_deployment_status)
                    .execute(&self.pool)
                    .await?;
            }

            reconciled_deployments.push(ReconciledDeployment {
                deployment_id: deployment.id,
                world_id: deployment.system_id,
                status: new_deployment_status.into(),
                runners: runner_reports,
            });
        }

        Ok(ReconcileReport {
            reconciled_deployments: reconciled_deployments.len(),
            healthy_instances: total_healthy,
            pending_instances: total_pending,
            failed_instances: total_failed,
            deployments: reconciled_deployments,
        })
    }
}
