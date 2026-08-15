use async_trait::async_trait;
use virgil_core::{
    context::DataScope,
    jobs::Job,
    plans::{ComponentBinding, ScopePolicy, TramPlan},
    policy::ExecutionAuthorizer,
};

pub struct PinnedPlanAuthorizer {
    scope: ScopePolicy,
}

impl PinnedPlanAuthorizer {
    pub fn new(plan: &TramPlan) -> Self {
        Self {
            scope: plan.security.scope,
        }
    }
}

#[async_trait]
impl ExecutionAuthorizer for PinnedPlanAuthorizer {
    async fn authorize_job(&self, job: &Job) -> anyhow::Result<()> {
        job.validate()?;
        match (self.scope, &job.execution.scope) {
            (ScopePolicy::PublicOnly, DataScope::Public)
            | (ScopePolicy::TenantOnly, DataScope::Private { .. })
            | (ScopePolicy::PublicOrTenant, _) => {}
            (ScopePolicy::PublicOnly, DataScope::Private { .. }) => {
                anyhow::bail!("tenant-scoped job sent to a public-only tram")
            }
            (ScopePolicy::TenantOnly, DataScope::Public) => {
                anyhow::bail!("public job sent to a tenant-only tram")
            }
        }
        if let Some(deadline) = job.execution.deadline_unix_ms {
            let now: u64 = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)?
                .as_millis()
                .try_into()?;
            anyhow::ensure!(now <= deadline, "job deadline has expired");
        }
        Ok(())
    }

    async fn authorize_binding(&self, job: &Job, binding: &ComponentBinding) -> anyhow::Result<()> {
        anyhow::ensure!(
            job.binding_id == binding.id,
            "job resolved to the wrong binding"
        );
        for input in &job.inputs {
            anyhow::ensure!(
                binding.accepts.contains(&input.contract),
                "input contract is not granted by the component binding"
            );
        }
        Ok(())
    }
}
