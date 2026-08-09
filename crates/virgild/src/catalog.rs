use async_trait::async_trait;
use uuid::Uuid;

use crate::{ComponentRelease, ControlPlaneError, DispatchJob, OutboxMessage};

#[async_trait]
pub trait ControlPlaneRepository: Send + Sync {
    async fn register_release(&self, release: &ComponentRelease) -> Result<(), ControlPlaneError>;
    async fn activate_release(
        &self,
        component_id: &str,
        version: &str,
    ) -> Result<(), ControlPlaneError>;
    async fn resolve_release(
        &self,
        component_id: &str,
        version: Option<&str>,
    ) -> Result<ComponentRelease, ControlPlaneError>;
    /// Atomically persists the job and its outbox event.
    async fn enqueue_job(&self, job: &DispatchJob) -> Result<(), ControlPlaneError>;
    async fn claim_outbox(
        &self,
        worker_id: Uuid,
        limit: i64,
    ) -> Result<Vec<OutboxMessage>, ControlPlaneError>;
    async fn mark_published(&self, id: Uuid) -> Result<(), ControlPlaneError>;
    async fn release_claim(&self, id: Uuid, error: &str) -> Result<(), ControlPlaneError>;
}
