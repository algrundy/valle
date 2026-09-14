use std::collections::HashSet;
use std::time::Duration;

use tokio::time::Instant;
use uuid::Uuid;

use super::proto::{
    DeploymentRow, ReconcileReport, ReconciledDeployment, ReconciledRunner, WorkerRow,
};
use crate::{
    data::pgsql::{
        postgres::PostgresRepository,
        queries::{
            insert::INSERT_RUNTIME_INSTANCE,
            select::{
                SELECT_ACTIVE_DEPLOYMENTS, SELECT_DEPLOYMENT_WORKERS_FOR_RECONCILE,
                SELECT_REPLICA_OBSERVATION_STATUS, SELECT_RUNNING_DEPLOYMENT_IDS,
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

/// How often the retirement wait loop re-checks whether a signalled replica
/// has reached the Vworker `Stopped` status.
const RETIRE_POLL_INTERVAL: Duration = Duration::from_millis(500);

impl PostgresRepository {
    /// Reconciles live container states against recorded PostgreSQL state.
    ///
    /// Probes each expected replica of non-stopped deployments. If a container
    /// was manually deleted or died, its runtime instance row is removed and
    /// its worker/deployment is updated to `failed` with the exact probe failure
    /// in `last_error`.
    ///
    /// The daemon runs this automatically from its runtime-controller task;
    /// `valled reconcile` remains available to force an immediate scoped or
    /// unscoped pass. Runtime status normally arrives first through the
    /// event-driven NATS consumer, while this pass independently verifies and
    /// converges the real actuator state.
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

            let mut deployment_healthy = 0usize;
            let mut deployment_pending = 0usize;
            let mut deployment_failed = 0usize;
            let workers = sqlx::query_as::<_, WorkerRow>(SELECT_DEPLOYMENT_WORKERS_FOR_RECONCILE)
                .bind(deployment.id)
                .fetch_all(&self.pool)
                .await?;

            // Ordinary scale-down: gracefully retire replicas above the
            // live desired count (SIGTERM, wait for the Vworker `Stopped`
            // observation or a deadline, then remove) before the drift
            // sweep below, which force-removes only genuine orphans.
            self.retire_excess_replicas(actuator, deployment.id, &workers)
                .await?;

            let expected_names = workers
                .iter()
                .flat_map(|worker| {
                    (0..worker.desired_replicas.max(0) as u32).map(|replica| {
                        actuator.instance_name(deployment.id, &worker.worker_id, replica)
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
            let mut failed_instances = Vec::new();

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
                        target_replicas: desired,
                        plan_digest: worker.plan_digest.clone(),
                    };
                    let instance_name = actuator.instance_name(
                        expected.deployment_id,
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
                            failed_instances.push(expected.clone());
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

            // Repair only replicas that the probe proved missing, unhealthy,
            // or pinned to the wrong immutable plan. Reapplying the complete
            // deployment here would restart healthy sibling runners and turn
            // ordinary self-healing into an avoidable outage.
            if !failed_instances.is_empty()
                && let Some(sqlx::types::Json(plan)) = deployment.deployment_plan.as_ref()
            {
                let topology_error = actuator
                    .ensure_topology(plan)
                    .await
                    .err()
                    .map(|error| error.to_string());
                let mut repaired = 0usize;

                for expected in &failed_instances {
                    let repair = match &topology_error {
                        Some(error) => Err(anyhow::anyhow!(error.clone())),
                        None => actuator.repair_instance(plan, expected).await,
                    };
                    let Some(report) = runner_reports
                        .iter_mut()
                        .find(|runner| runner.runner_id == expected.runner_id)
                    else {
                        continue;
                    };

                    match repair {
                        Ok(instance) => {
                            sqlx::query(INSERT_RUNTIME_INSTANCE)
                                .bind(deployment.id)
                                .bind(&expected.runner_id)
                                .bind(expected.replica as i32)
                                .bind(actuator.kind())
                                .bind(&instance.instance_id)
                                .bind(&instance.instance_name)
                                .execute(&self.pool)
                                .await?;
                            report.healthy_replicas += 1;
                            repaired += 1;
                        }
                        Err(error) => {
                            report.last_error = Some(format!(
                                "replica {} repair failed: {error}",
                                expected.replica
                            ));
                        }
                    }
                }

                deployment_healthy += repaired;
                deployment_failed = deployment_failed.saturating_sub(repaired);
                for report in &mut runner_reports {
                    if report.healthy_replicas == report.desired_replicas {
                        report.status = "healthy".into();
                        report.last_error = None;
                    } else if report.status != "starting" {
                        report.status = "failed".into();
                    }
                    sqlx::query(SET_RUNNER_RUNTIME_STATUS)
                        .bind(deployment.id)
                        .bind(&report.runner_id)
                        .bind(&report.status)
                        .bind(&report.last_error)
                        .execute(&self.pool)
                        .await?;
                }
                new_deployment_status = if runner_reports
                    .iter()
                    .all(|runner| runner.status == "healthy")
                {
                    "healthy"
                } else if runner_reports
                    .iter()
                    .any(|runner| runner.status == "starting")
                {
                    "starting"
                } else {
                    "failed"
                };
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

    /// Gracefully retires replicas above each worker's live desired count:
    /// highest-numbered first, SIGTERM, wait for the replica's runtime
    /// observation to reach `stopped`/`failed` or for `shutdown_grace` to
    /// elapse, then remove (forcing only past the deadline). Actuators that
    /// do not support surgical replica listing/signalling (the default
    /// trait methods bail) are skipped — nothing to retire without that
    /// support, and `prune_unexpected` remains as the drift-cleanup
    /// fallback for those actuators.
    async fn retire_excess_replicas(
        &self,
        actuator: &dyn RuntimeActuator,
        deployment_id: Uuid,
        workers: &[WorkerRow],
    ) -> Result<(), ControlPlaneError> {
        for worker in workers {
            let desired = worker.desired_replicas.max(0) as u32;
            let existing = match actuator
                .list_replicas(deployment_id, &worker.worker_id)
                .await
            {
                Ok(replicas) => replicas,
                Err(error) => {
                    tracing::debug!(
                        %error,
                        runner_id = %worker.worker_id,
                        "actuator does not support replica listing; skipping graceful retirement"
                    );
                    continue;
                }
            };
            let mut to_retire = existing
                .into_iter()
                .filter(|replica| *replica >= desired)
                .collect::<Vec<_>>();
            to_retire.sort_unstable_by(|a, b| b.cmp(a));

            for replica in to_retire {
                actuator
                    .signal_stop(deployment_id, &worker.worker_id, replica)
                    .await
                    .map_err(|error| {
                        ControlPlaneError::Internal(anyhow::anyhow!(
                            "failed to signal stop for deployment {deployment_id} runner `{}` replica {replica}: {error}",
                            worker.worker_id
                        ))
                    })?;

                let deadline = Instant::now() + actuator.shutdown_grace();
                let mut confirmed_stopped = false;
                loop {
                    let status = sqlx::query_scalar::<_, String>(SELECT_REPLICA_OBSERVATION_STATUS)
                        .bind(deployment_id)
                        .bind(&worker.worker_id)
                        .bind(replica as i32)
                        .fetch_optional(&self.pool)
                        .await?;
                    if matches!(status.as_deref(), Some("stopped") | Some("failed")) {
                        confirmed_stopped = true;
                        break;
                    }
                    if Instant::now() >= deadline {
                        break;
                    }
                    tokio::time::sleep(RETIRE_POLL_INTERVAL).await;
                }

                actuator
                    .remove_instance(deployment_id, &worker.worker_id, replica, !confirmed_stopped)
                    .await
                    .map_err(|error| {
                        ControlPlaneError::Internal(anyhow::anyhow!(
                            "failed to remove deployment {deployment_id} runner `{}` replica {replica}: {error}",
                            worker.worker_id
                        ))
                    })?;
            }
        }
        Ok(())
    }
}
