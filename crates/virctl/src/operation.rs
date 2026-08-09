use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// Stable command intent passed from the CLI parser to an implementation
/// backend. Keeping this serializable also makes `--emit` useful for inspecting
/// the exact request without contacting infrastructure.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "operation", rename_all = "snake_case")]
pub enum Operation {
    ComponentPublish(ComponentPublish),
    ReleaseRegister(JsonInput),
    ReleaseActivate(ReleaseActivate),
    DeploymentValidate(JsonInput),
    DeploymentApply(JsonInput),
    DeploymentRenderCompose(JsonInput),
    JobSubmit(JsonInput),
    JobInspect(JobInspect),
    SandboxUp(SandboxTarget),
    SandboxDown(SandboxTarget),
    SandboxStatus(SandboxTarget),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ComponentPublish {
    pub wasm: PathBuf,
    pub component_id: String,
    pub version: String,
    pub abi: String,
    pub input_contracts: Vec<String>,
    pub output_contracts: Vec<String>,
    pub capabilities: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JsonInput {
    /// `None` means read the JSON document from standard input.
    pub path: Option<PathBuf>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReleaseActivate {
    pub component_id: String,
    pub version: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JobInspect {
    pub job_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SandboxTarget {
    pub compose_file: PathBuf,
}
