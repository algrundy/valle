//! Adapter to the same durable inbox used by `valled submit`.
use tonic::Status;
use uuid::Uuid;
use valled::{
    data::pgsql::postgres::PostgresRepository,
    proto::{
        domain::{
            CompositionSource, NewSubmission, RunningDeploymentStatus, SubmissionReceipt,
            SubmissionStatus,
        },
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
    /// Submit, recording `source` with a newly created submission. A replay
    /// keeps whatever the original submission recorded.
    async fn submit_composition(
        &self,
        submission: &NewSubmission,
        world_id: &str,
        key_prefix: &str,
        source: &CompositionSource,
    ) -> Result<SubmissionReceipt, Status>;
    async fn composition_source(&self, id: Uuid) -> Result<Option<CompositionSource>, Status>;
    async fn latest_composition_source(
        &self,
        space_id: &str,
        composition_id: &str,
    ) -> Result<Option<CompositionSource>, Status>;
    async fn status(&self, id: Uuid) -> Result<Option<SubmissionStatus>, Status>;
    async fn retire_deployment(
        &self,
        _space_id: &str,
        _id: Uuid,
    ) -> Result<Option<String>, Status> {
        Err(Status::unimplemented(
            "Deployment retirement is unavailable",
        ))
    }
    async fn running_deployments(
        &self,
        space_id: &str,
    ) -> Result<Vec<RunningDeploymentStatus>, Status>;
    /// What an active deployment's target entry may fetch, if it has one.
    async fn deployment_target(
        &self,
        _space_id: &str,
        _world_id: &str,
        _deployment_id: Uuid,
    ) -> Result<Option<crate::proto::PipelineTarget>, Status> {
        Ok(None)
    }
}

#[tonic::async_trait]
impl SubmissionInbox for PostgresRepository {
    async fn submit_composition(
        &self,
        submission: &NewSubmission,
        world_id: &str,
        key_prefix: &str,
        source: &CompositionSource,
    ) -> Result<SubmissionReceipt, Status> {
        PostgresRepository::submit_composition(self, submission, world_id, key_prefix, source)
            .await
            .map_err(inbox_error)
    }

    async fn composition_source(&self, id: Uuid) -> Result<Option<CompositionSource>, Status> {
        PostgresRepository::composition_source(self, id)
            .await
            .map_err(inbox_error)
    }

    async fn latest_composition_source(
        &self,
        space_id: &str,
        composition_id: &str,
    ) -> Result<Option<CompositionSource>, Status> {
        PostgresRepository::latest_composition_source(self, space_id, composition_id)
            .await
            .map_err(inbox_error)
    }

    async fn status(&self, id: Uuid) -> Result<Option<SubmissionStatus>, Status> {
        self.submission_status(id).await.map_err(inbox_error)
    }

    async fn retire_deployment(&self, space_id: &str, id: Uuid) -> Result<Option<String>, Status> {
        self.request_workspace_undeploy(space_id, id)
            .await
            .map(|result| result.map(|request| request.status))
            .map_err(|error| match error {
                ControlPlaneError::Invalid(message) => Status::failed_precondition(message),
                error => inbox_error(error),
            })
    }

    async fn running_deployments(
        &self,
        space_id: &str,
    ) -> Result<Vec<RunningDeploymentStatus>, Status> {
        PostgresRepository::running_deployments(self, space_id)
            .await
            .map_err(inbox_error)
    }

    async fn deployment_target(
        &self,
        space_id: &str,
        world_id: &str,
        deployment_id: Uuid,
    ) -> Result<Option<crate::proto::PipelineTarget>, Status> {
        crate::services::execution::deployed_target(self, space_id, world_id, deployment_id).await
    }
}

pub fn source_proto(source: &CompositionSource) -> crate::proto::CompositionSource {
    crate::proto::CompositionSource {
        space_id: source.space_id.clone(),
        composition_id: source.composition_id.clone(),
        revision: source.revision as u64,
        content_digest: source.content_digest.clone(),
        composition_digest: source.composition_digest.clone(),
        world_id: source.world_id.clone(),
        catalog_digest: source.catalog_digest.clone(),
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
