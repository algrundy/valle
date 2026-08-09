use std::collections::BTreeSet;

use proto::component::{ComponentId, ComponentVersion, ContractId, HostCapability};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "ExtractionManifestWire")]
pub struct ExtractionManifest {
    pub schema_version: u32,
    pub graph_id: String,
    pub revision: u32,
    pub stages: Vec<ExtractionStage>,
}

#[derive(Deserialize)]
struct ExtractionManifestWire {
    schema_version: u32,
    graph_id: String,
    revision: u32,
    stages: Vec<ExtractionStage>,
}

impl TryFrom<ExtractionManifestWire> for ExtractionManifest {
    type Error = String;
    fn try_from(value: ExtractionManifestWire) -> Result<Self, Self::Error> {
        Self::validated(
            value.schema_version,
            value.graph_id,
            value.revision,
            value.stages,
        )
        .map_err(|error| error.to_string())
    }
}

impl ExtractionManifest {
    pub fn validated(
        schema_version: u32,
        graph_id: impl Into<String>,
        revision: u32,
        stages: Vec<ExtractionStage>,
    ) -> anyhow::Result<Self> {
        let graph_id = graph_id.into();
        anyhow::ensure!(
            schema_version > 0,
            "extraction manifest schema version must be positive"
        );
        anyhow::ensure!(!graph_id.trim().is_empty(), "extraction graph id is empty");
        anyhow::ensure!(revision > 0, "extraction graph revision must be positive");
        anyhow::ensure!(!stages.is_empty(), "extraction graph has no stages");
        let mut stage_ids = BTreeSet::new();
        for stage in &stages {
            stage.validate()?;
            anyhow::ensure!(
                stage_ids.insert(stage.stage_id.as_str()),
                "duplicate extraction stage id: {}",
                stage.stage_id
            );
        }
        Ok(Self {
            schema_version,
            graph_id,
            revision,
            stages,
        })
    }

    pub fn stage(&self, id: &str) -> Option<&ExtractionStage> {
        self.stages.iter().find(|stage| stage.stage_id == id)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExtractionStage {
    pub stage_id: String,
    pub kind: StageKind,
    pub component_id: ComponentId,
    pub component_version: ComponentVersion,
    pub accepts: BTreeSet<ContractId>,
    pub emits: BTreeSet<ContractId>,
    pub allowed_host_capabilities: BTreeSet<HostCapability>,
    pub limits: StageLimits,
}

impl ExtractionStage {
    fn validate(&self) -> anyhow::Result<()> {
        anyhow::ensure!(
            !self.stage_id.trim().is_empty(),
            "extraction stage id is empty"
        );
        anyhow::ensure!(
            !self.accepts.is_empty(),
            "extraction stage accepts no contracts"
        );
        anyhow::ensure!(
            !self.emits.is_empty(),
            "extraction stage emits no contracts"
        );
        self.limits.validate()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StageKind {
    Decode,
    Segment,
    Analyze,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StageLimits {
    pub maximum_memory_bytes: u64,
    pub maximum_fuel: u64,
    pub timeout_ms: u64,
    pub maximum_output_bytes: u64,
}

impl StageLimits {
    fn validate(&self) -> anyhow::Result<()> {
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
