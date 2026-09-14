use std::collections::HashSet;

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
                SELECT_RUNNING_DEPLOYMENT_IDS,
            },
            update::{
                DELETE_RUNTIME_INSTANCES, SET_DEPLOYMENT_RUNTIME_STATUS, SET_RUNNER_RUNTIME_STATUS,
            },
        },
    },
    deploy::runtime::{RunnerObservation, RunnerTarget, RuntimeActuator},
    proto::error::ControlPlaneError,
};

impl PostgresRepository {
    /// Converges recorded desired state onto the runtime and records what the
    /// runtime reports back.
    ///
    /// Each recorded deployment's runners are converged onto their live
    /// `deployment_workers.desired_replicas` through the actuator, which
    /// restores its controller's desired state — it does not repair, signal,
    /// or remove individual replicas. Scaling down is a replica-count change;
    /// the runtime performs the graceful stop itself.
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

            // Convergence needs the immutable plan the revision was published
            // from. Without it there is no expected specification to restore,
            // so the deployment is reported untouched rather than guessed at.
            let Some(sqlx::types::Json(plan)) = deployment.deployment_plan.clone() else {
                tracing::warn!(
                    deployment_id = %deployment.id,
                    "deployment has no stored plan; skipping runtime convergence"
                );
                reconciled_deployments.push(ReconciledDeployment {
                    deployment_id: deployment.id,
                    world_id: deployment.system_id,
                    desired_state: deployment.desired_state,
                    status: deployment.status,
                    cleanup: None,
                    last_error: Some(format!(
                        "deployment {} has no stored plan; refusing ambiguous runtime convergence",
                        deployment.id
                    )),
                    runners: Vec::new(),
                });
                continue;
            };

            let workers = sqlx::query_as::<_, WorkerRow>(SELECT_DEPLOYMENT_WORKERS_FOR_RECONCILE)
                .bind(deployment.id)
                .fetch_all(&self.pool)
                .await?;
            let targets = workers
                .iter()
                .map(|worker| RunnerTarget {
                    runner_id: worker.worker_id.clone(),
                    desired_replicas: worker.desired_replicas.max(0) as u32,
                    plan_digest: worker.plan_digest.clone(),
                })
                .collect::<Vec<_>>();

            let observations = actuator.converge(&plan, &targets).await.map_err(|error| {
                ControlPlaneError::Internal(anyhow::anyhow!(
                    "failed to converge deployment {}: {error}",
                    deployment.id
                ))
            })?;

            let mut runner_reports = Vec::new();
            for observation in &observations {
                let worker = workers
                    .iter()
                    .find(|worker| worker.worker_id == observation.runner_id);
                let status = observation.status.status();
                let last_error = observation.status.reason().map(str::to_owned);

                match status {
                    "healthy" => total_healthy += observation.ready_replicas as usize,
                    "starting" => {
                        total_healthy += observation.ready_replicas as usize;
                        total_pending += observation
                            .desired_replicas
                            .saturating_sub(observation.ready_replicas)
                            as usize;
                    }
                    _ => {
                        total_failed += observation
                            .desired_replicas
                            .saturating_sub(observation.ready_replicas)
                            .max(1) as usize;
                    }
                }

                if worker
                    .is_none_or(|worker| worker.status != status || worker.last_error != last_error)
                {
                    sqlx::query(SET_RUNNER_RUNTIME_STATUS)
                        .bind(deployment.id)
                        .bind(&observation.runner_id)
                        .bind(status)
                        .bind(&last_error)
                        .execute(&self.pool)
                        .await?;
                }

                self.replace_runtime_instances(deployment.id, actuator.kind(), observation)
                    .await?;

                runner_reports.push(ReconciledRunner {
                    runner_id: observation.runner_id.clone(),
                    status: status.into(),
                    desired_replicas: observation.desired_replicas,
                    healthy_replicas: observation.ready_replicas,
                    last_error,
                });
            }

            let new_deployment_status = if runner_reports.is_empty() {
                deployment.status.as_str()
            } else if runner_reports
                .iter()
                .all(|runner| runner.status == "healthy")
            {
                "healthy"
            } else if runner_reports
                .iter()
                .any(|runner| runner.status == "failed")
            {
                "failed"
            } else {
                "starting"
            };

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
                    tracing::warn!(%error, "orphan resource sweep failed");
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

    /// Replaces one runner's recorded instance snapshot with what the runtime
    /// currently reports, so `valled status` never describes pods that are no
    /// longer there.
    async fn replace_runtime_instances(
        &self,
        deployment_id: Uuid,
        runtime_kind: &str,
        observation: &RunnerObservation,
    ) -> Result<(), ControlPlaneError> {
        let mut transaction = self.pool.begin().await?;

        sqlx::query(DELETE_RUNTIME_INSTANCES)
            .bind(deployment_id)
            .bind(&observation.runner_id)
            .execute(&mut *transaction)
            .await?;

        for instance in &observation.instances {
            sqlx::query(INSERT_RUNTIME_INSTANCE)
                .bind(deployment_id)
                .bind(&observation.runner_id)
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
