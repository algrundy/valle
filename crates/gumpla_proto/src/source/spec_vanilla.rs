use serde::Deserialize;
use std::collections::HashMap;

#[derive(Debug, Clone, Deserialize)]
pub struct SourceSpec {
    pub provider: String,
    pub dataset: String,
    pub schedule: String,

    #[serde(default)]
    pub tags: Vec<String>,

    #[serde(default)]
    pub pipeline: Vec<String>,

    pub fetch: FetchSpec,

    #[serde(default)]
    pub params: HashMap<String, serde_yaml::Value>,

    #[serde(default)]
    pub execution: ExecutionSpec,

    pub files: Vec<SourceFile>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct FetchSpec {
    #[serde(rename = "type")]
    pub r#type: String,
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct ExecutionSpec {
    pub max_concurrency: Option<usize>,
    pub delay_between_files_ms: Option<u64>,
    pub timeout_secs: Option<u64>,
    pub limit_per_cycle: Option<u32>,
    pub retry_count: Option<u32>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct SourceFile {
    pub name: String,

    #[serde(default)]
    pub role: Option<String>,

    pub url: String,

    #[serde(default)]
    pub discovered_from: Option<String>,

    #[serde(default)]
    pub extension: Option<String>,

    #[serde(default)]
    pub chamber: Option<String>,
}

#[derive(Debug, Clone)]
pub struct DiscoveredFile {
    pub name: String, // "roll001"
    pub url: String,
    pub source_file: String, // "house_votes_index"
}

#[derive(Debug, serde::Serialize, Clone)]
pub struct DownloadedFile {
    pub name: String,
    pub url: String,
    pub path: String,
    pub bytes: u64,
    pub sha256: String,
}
