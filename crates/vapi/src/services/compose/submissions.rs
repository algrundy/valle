//! Adapter to the same durable inbox used by `valled submit`.
use tonic::Status;
use uuid::Uuid;
use valled::{
    data::pgsql::postgres::PostgresRepository,
    proto::{
        domain::{NewSubmission, RunningDeploymentStatus, SubmissionReceipt, SubmissionStatus},
        error::ControlPlaneError,
    },
};

/// Valled's status query returns deployment history for a manifest. Observe
/// the greatest immutable revision per world so database clock ordering can
/// never make an earlier attempt mask a retry.
pub fn latest_deployments(
    history: Vec<valled::proto::domain::SubmissionDeploymentStatus>,
) -> Vec<valled::proto::domain::SubmissionDeploymentStatus> {
    let mut latest = std::collections::BTreeMap::<
        String,
        valled::proto::domain::SubmissionDeploymentStatus,
    >::new();
    for deployment in history {
        let replace = latest
            .get(&deployment.system_id)
            .is_none_or(|old| deployment.revision > old.revision);
        if replace {
            latest.insert(deployment.system_id.clone(), deployment);
        }
    }
    latest.into_values().collect()
}

#[tonic::async_trait]
pub trait SubmissionInbox: Send + Sync {
    async fn submit_composition(
        &self,
        submission: &NewSubmission,
        world_id: &str,
        key_prefix: &str,
    ) -> Result<SubmissionReceipt, Status>;
    async fn status(&self, id: Uuid) -> Result<Option<SubmissionStatus>, Status>;
    async fn running_deployments(
        &self,
        space_id: &str,
    ) -> Result<Vec<RunningDeploymentStatus>, Status>;
}

#[tonic::async_trait]
impl SubmissionInbox for PostgresRepository {
    async fn submit_composition(
        &self,
        submission: &NewSubmission,
        world_id: &str,
        key_prefix: &str,
    ) -> Result<SubmissionReceipt, Status> {
        PostgresRepository::submit_composition(self, submission, world_id, key_prefix)
            .await
            .map_err(inbox_error)
    }

    async fn status(&self, id: Uuid) -> Result<Option<SubmissionStatus>, Status> {
        self.submission_status(id).await.map_err(inbox_error)
    }

    async fn running_deployments(
        &self,
        space_id: &str,
    ) -> Result<Vec<RunningDeploymentStatus>, Status> {
        PostgresRepository::running_deployments(self, space_id)
            .await
            .map_err(inbox_error)
    }
}

fn inbox_error(error: ControlPlaneError) -> Status {
    match error {
        ControlPlaneError::IdempotencyConflict { .. } => Status::already_exists(
            "This request key was used for different source. Validate and start a new deployment.",
        ),
        ControlPlaneError::WorldAlreadyDeployed { world_id } => Status::already_exists(format!(
            "System `{world_id}` already has a deployment or submission in progress. Open Deployed systems to inspect it."
        )),
        error => {
            tracing::error!(%error, "composition inbox operation failed");
            Status::unavailable(
                "Valled's submission database is unavailable. Retry with the same request key.",
            )
        }
    }
}
