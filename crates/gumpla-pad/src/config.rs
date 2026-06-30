use anyhow::Result;
use serde::Deserialize;
use std::{collections::BTreeMap, fs, path::Path};

#[derive(Debug, Deserialize)]
pub struct PadConfig {
    pub job: String,
    pub base: String,
    pub inputs: BTreeMap<String, InputConfig>,
    pub joins: Vec<JoinConfig>,
    pub output: OutputConfig,
}

#[derive(Debug, Deserialize)]
pub struct InputConfig {
    pub path: String,

    #[serde(default = "default_delimiter")]
    pub delimiter: String,
}

#[derive(Debug, Deserialize)]
pub struct JoinConfig {
    pub input: String,
    pub kind: Option<JoinKind>,
    pub on: BTreeMap<String, String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum JoinKind {
    Inner,
    Left,
}

#[derive(Debug, Deserialize)]
pub struct OutputConfig {
    pub path: String,

    #[serde(default = "default_delimiter")]
    pub delimiter: String,

    pub fields: Vec<String>,
}

fn default_delimiter() -> String {
    "\t".to_string()
}

impl PadConfig {
    pub fn from_path(path: impl AsRef<Path>) -> Result<Self> {
        let text = fs::read_to_string(path)?;
        Ok(serde_yaml::from_str(&text)?)
    }
}

pub fn delimiter_byte(s: &str) -> u8 {
    match s {
        "\\t" | "\t" => b'\t',
        "," => b',',
        "|" => b'|',
        other => other.as_bytes()[0],
    }
}
