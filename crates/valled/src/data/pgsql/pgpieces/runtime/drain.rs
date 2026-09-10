use super::proto::{DeploymentRow, ReconciledDeployment};
use crate::{
    data::pgsql::{
        postgres::PostgresRepository,
        queries::{select::SELECT_DRAINING_DEPLOYMENTS, update::FINISH_DRAINING_DEPLOYMENT},
    },
    deploy::runtime::RuntimeActuator,
    proto::error::ControlPlaneError,
};

impl PostgresRepository {
    /// Advances every draining revision one step: a revision stays
    /// `draining` (and keeps serving) until its consumers report zero
    /// pending and zero ack-pending messages, at which point it is handed to
    /// the same cleanup path an ordinary undeploy uses. Never destroys
    /// anything itself if messages are still in flight.
    pub async fn drain_deployments(
        &self,
        actuator: &dyn RuntimeActuator,
    ) -> Result<Vec<ReconciledDeployment>, ControlPlaneError> {
        let deployments = sqlx::query_as::<_, DeploymentRow>(SELECT_DRAINING_DEPLOYMENTS)
            .fetch_all(&self.pool)
            .await?;

        let mut reports = Vec::new();
        for mut deployment in deployments {
            let Some(sqlx::types::Json(plan)) = &deployment.deployment_plan else {
                tracing::warn!(
                    deployment_id = %deployment.id,
                    "draining deployment has no stored plan; leaving it draining for manual review"
                );
                continue;
            };

            match actuator.drain_status(plan).await {
                Ok(status) if status.drained => {
                    sqlx::query(FINISH_DRAINING_DEPLOYMENT)
                        .bind(deployment.id)
                        .execute(&self.pool)
                        .await?;
                    // Reflect the update just applied above so the report
                    // and the cleanup short-circuit see the current state
                    // rather than the pre-drain snapshot.
                    deployment.desired_state = "stopped".into();
                    deployment.status = "stopping".into();
                    reports.push(
                        self.stopping_deployment_report(actuator, deployment)
                            .await?,
                    );
                }
                Ok(_) => {
                    // Still draining: leave it alone for the next pass.
                }
                Err(error) => {
                    tracing::warn!(
                        deployment_id = %deployment.id,
                        %error,
                        "could not check drain status; will retry next pass"
                    );
                }
            }
        }
        Ok(reports)
    }
}
