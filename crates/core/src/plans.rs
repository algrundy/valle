use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use crate::{
    audit::AuditPlan,
    components::{ComponentId, ComponentVersion, ContractId, HostCapability},
    objects::validate_token,
};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeploymentPlan {
    pub schema_version: u32,
    pub subsystem: SubsystemPlan,
    pub worker: WorkerPlan,
}

impl DeploymentPlan {
    pub fn validate(&self) -> anyhow::Result<()> {
        anyhow::ensure!(
            self.schema_version > 0,
            "deployment plan schema version must be positive"
        );
        self.subsystem.validate()?;
        self.worker.validate()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubsystemPlan {
    pub id: String,
    pub pipeline: PipelinePlan,
    pub security: SecurityPlan,
    pub transport: TransportPlan,
    pub audit: AuditPlan,
}

impl SubsystemPlan {
    fn validate(&self) -> anyhow::Result<()> {
        validate_token("subsystem id", &self.id)?;
        self.pipeline.validate()?;
        self.audit.validate()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PipelinePlan {
    pub stages: Vec<StagePlan>,
}

impl PipelinePlan {
    fn validate(&self) -> anyhow::Result<()> {
        anyhow::ensure!(!self.stages.is_empty(), "pipeline has no stages");
        let mut ids = BTreeSet::new();
        for stage in &self.stages {
            stage.validate()?;
            anyhow::ensure!(
                ids.insert(stage.id.as_str()),
                "duplicate stage id: {}",
                stage.id
            );
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StagePlan {
    pub id: String,
    pub component: ComponentSelector,
    pub accepts: BTreeSet<ContractId>,
    pub emits: BTreeSet<ContractId>,
    pub capabilities: BTreeSet<HostCapability>,
    pub limits: StageLimits,
}

impl StagePlan {
    fn validate(&self) -> anyhow::Result<()> {
        validate_token("stage id", &self.id)?;
        anyhow::ensure!(!self.accepts.is_empty(), "stage accepts no contracts");
        anyhow::ensure!(!self.emits.is_empty(), "stage emits no contracts");
        self.limits.validate()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ComponentSelector {
    pub id: ComponentId,
    pub version: Option<ComponentVersion>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StageLimits {
    pub maximum_memory_bytes: u64,
    pub maximum_fuel: u64,
    pub timeout_ms: u64,
    pub maximum_output_bytes: u64,
}

impl StageLimits {
    pub fn validate(&self) -> anyhow::Result<()> {
        anyhow::ensure!(
            self.maximum_memory_bytes > 0,
            "stage memory limit must be positive"
        );
        anyhow::ensure!(self.maximum_fuel > 0, "stage fuel limit must be positive");
        anyhow::ensure!(self.timeout_ms > 0, "stage timeout must be positive");
        anyhow::ensure!(
            self.maximum_output_bytes > 0,
            "stage output limit must be positive"
        );
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkerPlan {
    pub artifact_cache_bytes: u64,
    pub compiled_cache_bytes: u64,
    pub maximum_concurrency: u32,
}

impl WorkerPlan {
    fn validate(&self) -> anyhow::Result<()> {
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
