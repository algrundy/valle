use std::collections::{BTreeMap, HashSet};
use uuid::Uuid;

use super::proto::{DeploymentRow, ReconcileReport, ReconciledDeployment, ReconciledRunner, WorkerRow};
use crate::{
    data::pgsql::{
        postgres::PostgresRepository,
        queries::{
            insert::INSERT_RUNTIME_INSTANCE,
            select::{
                SELECT_ACTIVE_DEPLOYMENTS, SELECT_DEPLOYMENT_WORKERS_FOR_RECONCILE,
                SELECT_RUNNING_DEPLOYMENT_IDS,
            },
            update::{
                DELETE_RUNTIME_INSTANCE_REPLICA, SET_DEPLOYMENT_RUNTIME_STATUS,
                SET_RUNNER_RUNTIME_STATUS,
            },
        },
    },
    deploy::runtime::{ExpectedInstance, InstanceProbe, RuntimeActuator},
    proto::error::ControlPlaneError,
};

impl PostgresRepository {
    /// Reconciles live container states against recorded PostgreSQL state.
    ///
    /// Probes each expected replica of non-stopped deployments. If a container
    /// was manually deleted or died, its runtime instance row is removed and
    /// its worker/deployment is updated to `failed` with the exact probe failure
    /// in `last_error`.
    ///
    /// This remains available as the explicit `valled reconcile` manual
    /// diagnostic/repair command. Normal daemon operation no longer calls
    /// this: runtime status now arrives through the event-driven NATS
    /// consumer in `crate::transport::runtime_events`.
    pub async fn reconcile_runtime(
        &self,
        actuator: &dyn RuntimeActuator,
        world_id: Option<&str>,
        deployment_id: Option<Uuid>,
    ) -> Result<ReconcileReport, ControlPlaneError> {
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
            if deployment.desired_state == "stopped" {
                reconciled_deployments.push(
                    self.stopping_deployment_report(actuator, deployment)
                        .await?,
                );
                continue;
            }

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
                            .collect::<BTreeMap<_, _>>();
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
                desired_state: deployment.desired_state,
                status: new_deployment_status.into(),
                cleanup: None,
                last_error: None,
                runners: runner_reports,
            });
        }

        let mut orphaned_instances_removed = Vec::new();
        if world_id.is_none() && deployment_id.is_none() {
            let active_running_ids = sqlx::query_scalar::<_, Uuid>(SELECT_RUNNING_DEPLOYMENT_IDS)
                .fetch_all(&self.pool)
                .await?
                .into_iter()
                .collect::<HashSet<_>>();
            match actuator.sweep_orphans(&active_running_ids).await {
                Ok(orphans) => {
                    orphaned_instances_removed = orphans;
                }
                Err(error) => {
                    tracing::warn!(%error, "orphan container sweep failed");
                }
            }
        }

        Ok(ReconcileReport {
            reconciled_deployments: reconciled_deployments.len(),
            healthy_instances: total_healthy,
            pending_instances: total_pending,
            failed_instances: total_failed,
            orphaned_instances_removed,
            deployments: reconciled_deployments,
        })
    }
}

