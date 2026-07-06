use std::collections::HashMap;

use gumpla_core::vanilla::gumbot_vanilla::{
    result_vanilla::GumbotResult,
    spec_vanilla::{DiscoveredFile, DownloadedFile, SourceSpec},
};

pub struct Acquisition {
    pub provider: String,
    pub dataset: String,
    pub target_type: String,
    pub target_key: String,
    pub url: String,
    pub status: String,
    pub priority: i64,
    pub attempts: i64,
    pub max_attempts: i64,
    pub discovered_at: String,
    pub next_attempt_at: Option<String>,
    pub started_at: Option<String>,
    pub completed_at: Option<String>,
    pub last_error: Option<String>,
    pub output_path: Option<String>,
    pub sha256: Option<String>,
    pub bytes: Option<i64>,
}

#[derive(Debug, sqlx::FromRow)]
pub struct QueueRow {
    pub id: i64,
    pub provider: String,
    pub dataset: String,
    pub target_type: String,
    pub target_key: String,
    pub url: String,
    pub status: String,
    pub priority: i64,
    pub attempts: i64,
    pub max_attempts: i64,
}

fn yaml_path<'a>(root: &'a serde_yaml::Value, keys: &[&str]) -> Option<&'a serde_yaml::Value> {
    let mut current = root;
    for key in keys {
        current = current.get(key)?;
    }
    Some(current)
}

fn value_to_string(value: &serde_yaml::Value) -> Option<String> {
    match value {
        serde_yaml::Value::String(s) => Some(s.clone()),
        serde_yaml::Value::Number(n) => Some(n.to_string()),
        serde_yaml::Value::Bool(b) => Some(b.to_string()),
        _ => None,
    }
}

pub struct LoadedSource {
    pub spec: SourceSpec,
    pub doc: serde_yaml::Value,
}

pub trait YamlValueExt {
    fn as_str_val(&self) -> anyhow::Result<&str>;
    fn as_i64_val(&self) -> anyhow::Result<i64>;
    fn as_bool_val(&self) -> anyhow::Result<bool>;
    fn as_f64_val(&self) -> anyhow::Result<f64>;
}

impl YamlValueExt for serde_yaml::Value {
    fn as_str_val(&self) -> anyhow::Result<&str> {
        self.as_str()
            .ok_or_else(|| anyhow::anyhow!("expected string, got {:?}", self))
    }
    fn as_i64_val(&self) -> anyhow::Result<i64> {
        self.as_i64()
            .ok_or_else(|| anyhow::anyhow!("expected integer, got {:?}", self))
    }
    fn as_bool_val(&self) -> anyhow::Result<bool> {
        self.as_bool()
            .ok_or_else(|| anyhow::anyhow!("expected bool, got {:?}", self))
    }
    fn as_f64_val(&self) -> anyhow::Result<f64> {
        self.as_f64()
            .ok_or_else(|| anyhow::anyhow!("expected number, got {:?}", self))
    }
}

#[derive(Debug, Clone, serde::Deserialize, serde::Serialize)]
pub struct SourceConfig {
    pub id: String,
    pub provider: String,
    pub dataset: String,
    pub schedule: Option<String>,
    pub worker: WorkerKind,
    pub recipe: String,
    pub job_kind: JobKind,
    pub lane: Option<String>,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub execution: ExecutionPolicy,
    #[serde(default)]
    pub config: serde_json::Value,
}

#[derive(Debug, Clone, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkerKind {
    Deno,
}

#[derive(Debug, Clone, serde::Deserialize, serde::Serialize)]
pub enum JobKind {
    DatasetFetch,
    PageCapture,
    ResourceCapture,
}

#[derive(Debug, Clone, Default, serde::Deserialize, serde::Serialize)]
pub struct ExecutionPolicy {
    pub max_concurrency: Option<u32>,
    pub delay_between_files_ms: Option<u64>,
    pub timeout_secs: Option<u64>,
    pub retry_count: Option<u32>,
}

#[derive(Debug, Clone, serde::Deserialize, serde::Serialize)]
pub struct DenoJobPayload {
    pub job_id: String,
    pub source_id: String,
    pub provider: String,
    pub dataset: String,
    pub recipe: String,
    pub job_kind: JobKind,
    pub lane: Option<String>,
    pub execution: ExecutionPolicy,
    pub config: serde_json::Value,
}
