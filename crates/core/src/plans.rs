use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use crate::{
    audit::AuditPlan,
    components::{ComponentDescriptor, ComponentId, ComponentVersion, ContractId, HostCapability},
    jobs::InvocationLimits,
    objects::validate_token,
};

/// One independently deployed subscription and its complete runtime authority.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TramPlan {
    pub schema_version: u32,
    pub subsystem_id: String,
    pub tram_id: String,

    pub bindings: Vec<ComponentBinding>,

    pub transport: TransportPlan,
    pub security: SecurityPlan,
    pub audit: AuditPlan,
    pub worker: WorkerPlan,
}

impl TramPlan {
    pub fn validate(&self) -> anyhow::Result<()> {
        anyhow::ensure!(
            self.schema_version > 0,
            "tram plan schema version must be positive"
        );
        validate_token("subsystem id", &self.subsystem_id)?;
        validate_token("tram id", &self.tram_id)?;
        anyhow::ensure!(!self.bindings.is_empty(), "tram plan declares no bindings");

        let mut seen = BTreeSet::new();
        for binding in &self.bindings {
            binding.validate()?;
            anyhow::ensure!(
                seen.insert(binding.id.as_str()),
                "duplicate component binding id `{}`",
                binding.id
            );
        }

        self.audit.validate()?;
        self.worker.validate()
    }

    /// Looks up a binding by id within this pinned plan. This is the single
    /// place a worker (or the control plane, defense-in-depth) resolves the
    /// authority a `Job` is allowed to invoke against.
    pub fn binding(&self, binding_id: &str) -> anyhow::Result<&ComponentBinding> {
        self.bindings
            .iter()
            .find(|binding| binding.id == binding_id)
            .ok_or_else(|| anyhow::anyhow!("unknown component binding id `{binding_id}`"))
    }
}

/// What one component may be invoked as within a `TramPlan`,
/// what it may exchange, and the resource ceiling it may consume.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ComponentBinding {
    pub id: String,

    pub component_id: ComponentId,
    pub version: Option<ComponentVersion>,

    pub accepts: BTreeSet<ContractId>,
    pub emits: BTreeSet<ContractId>,

    pub capabilities: BTreeSet<HostCapability>,
    pub limits: InvocationLimits,
}

impl ComponentBinding {
    fn validate(&self) -> anyhow::Result<()> {
        validate_token("component binding id", &self.id)?;
        anyhow::ensure!(
            !self.accepts.is_empty(),
            "component binding accepts no contracts"
        );
        anyhow::ensure!(
            !self.emits.is_empty(),
            "component binding emits no contracts"
        );
        self.limits.validate()
    }

    /// The tram binding is the sole authority over what a component may do.
    /// A descriptor's declared needs may only ever be validated against it,
    /// never expand it: component id/version must match, declared contracts
    /// and capabilities must be subsets, and any descriptor default limits
    /// may only tighten (never loosen) the binding's ceiling.
    ///
    /// Returns the effective invocation limits on success.
    pub fn authorize_descriptor(
        &self,
        descriptor: &ComponentDescriptor,
    ) -> anyhow::Result<InvocationLimits> {
        anyhow::ensure!(
            descriptor.component_id == self.component_id,
            "descriptor component id `{}` does not match tram binding `{}`",
            descriptor.component_id.as_str(),
            self.component_id.as_str()
        );
        if let Some(version) = &self.version {
            anyhow::ensure!(
                &descriptor.version == version,
                "descriptor version `{}` does not match tram binding version `{}`",
                descriptor.version.as_str(),
                version.as_str()
            );
        }
        anyhow::ensure!(
            descriptor.accepts.is_subset(&self.accepts),
            "descriptor accepts a contract not permitted by its tram binding"
        );
        anyhow::ensure!(
            descriptor.emits.is_subset(&self.emits),
            "descriptor emits a contract not permitted by its tram binding"
        );
        anyhow::ensure!(
            descriptor
                .required_capabilities
                .is_subset(&self.capabilities),
            "descriptor requires a capability not granted by its tram binding"
        );

        Ok(self.limits.effective(descriptor.default_limits.as_ref()))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkerPlan {
    pub minimum_replicas: u32,
    pub maximum_replicas: u32,
    pub artifact_cache_bytes: u64,
    pub compiled_cache_bytes: u64,
    pub maximum_concurrency: u32,
}

impl WorkerPlan {
    fn validate(&self) -> anyhow::Result<()> {
        anyhow::ensure!(
            self.minimum_replicas > 0,
            "minimum replicas must be positive"
        );
        anyhow::ensure!(
            self.maximum_replicas >= self.minimum_replicas,
            "maximum replicas is below minimum replicas"
        );
        anyhow::ensure!(
            self.artifact_cache_bytes > 0,
            "artifact cache must be positive"
        );
        anyhow::ensure!(
            self.compiled_cache_bytes > 0,
            "compiled cache must be positive"
        );
        anyhow::ensure!(
            self.maximum_concurrency > 0,
            "worker concurrency must be positive"
        );
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SecurityPlan {
    pub scope: ScopePolicy,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScopePolicy {
    PublicOnly,
    TenantOnly,
    PublicOrTenant,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TransportPlan {
    pub input: InputTransport,
    pub output: OutputTransport,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum InputTransport {
    Local,
    Nats { subject: String, consumer: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum OutputTransport {
    Stdout,
    Nats { subject: String },
}
