//! Adapter to the same durable inbox used by `valled submit`.
use tonic::Status;
use uuid::Uuid;
use valled::{
    data::pgsql::postgres::PostgresRepository,
    proto::{
        domain::{NewSubmission, SubmissionReceipt, SubmissionStatus},
        error::ControlPlaneError,
    },
};

/// Valled's status query returns deployment history for a manifest. Observe
/// the latest attempt per world so an earlier failure cannot mask a retry.
pub fn latest_deployments(
    history: Vec<valled::proto::domain::SubmissionDeploymentStatus>,
) -> Vec<valled::proto::domain::SubmissionDeploymentStatus> {
    let mut latest = std::collections::BTreeMap::<
        String,
        valled::proto::domain::SubmissionDeploymentStatus,
    >::new();
    for deployment in history {
        let replace = latest.get(&deployment.system_id).is_none_or(|old| {
            (deployment.created_at, deployment.deployment_id) > (old.created_at, old.deployment_id)
        });
        if replace {
            latest.insert(deployment.system_id.clone(), deployment);
        }
    }
    latest.into_values().collect()
}

#[tonic::async_trait]
pub trait SubmissionInbox: Send + Sync {
    async fn submit(&self, submission: &NewSubmission) -> Result<SubmissionReceipt, Status>;
    async fn status(&self, id: Uuid) -> Result<Option<SubmissionStatus>, Status>;
}

#[tonic::async_trait]
impl SubmissionInbox for PostgresRepository {
    async fn submit(&self, submission: &NewSubmission) -> Result<SubmissionReceipt, Status> {
        self.submit_submission(submission)
            .await
            .map_err(inbox_error)
    }

    async fn status(&self, id: Uuid) -> Result<Option<SubmissionStatus>, Status> {
        self.submission_status(id).await.map_err(inbox_error)
    }
}

fn inbox_error(error: ControlPlaneError) -> Status {
    match error {
        ControlPlaneError::IdempotencyConflict { .. } => Status::already_exists(
            "This request key was used for different source. Validate and start a new deployment.",
        ),
        error => {
            tracing::error!(%error, "composition inbox operation failed");
            Status::unavailable(
                "Valled's submission database is unavailable. Retry with the same request key.",
            )
        }
    }
}
