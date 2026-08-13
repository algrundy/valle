use async_trait::async_trait;

use crate::{jobs::Job, plans::ComponentBinding};

/// Pluggable authorization hook (for example, tenant scoping) layered on top
/// of the structural checks `ComponentBinding::authorize_descriptor`
/// performs. This trait does not decide whether a descriptor fits its
/// binding — that is a pure, unconditional structural rule — it decides
/// whether this caller/job is allowed to run at all.
#[async_trait]
pub trait ExecutionAuthorizer: Send + Sync {
    async fn authorize_job(&self, job: &Job) -> anyhow::Result<()>;
    async fn authorize_binding(&self, job: &Job, binding: &ComponentBinding) -> anyhow::Result<()>;
}
