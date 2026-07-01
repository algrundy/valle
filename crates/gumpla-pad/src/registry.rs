use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::{fs, path::Path};

use crate::structured::{ArtifactSpec, InputFormatSpec};

/// Physical/source metadata that gumlang should not carry.
///
/// This is the small survivor from the old source YAML: where the artifact
/// lives and how a structured file should be parsed. The fact language should
/// reference logical source ids/aliases, while gumpla-pad resolves these records
/// at runtime after capture announces an artifact.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SourceMetadata {
    pub source_id: String,
    pub source_kind: String,
    pub artifact: ArtifactSpec,
    pub input: InputFormatSpec,
}

impl SourceMetadata {
    pub fn from_yaml_file(path: impl AsRef<Path>) -> Result<Self> {
        let bytes = fs::read(path)?;
        Ok(serde_yaml::from_slice(&bytes)?)
    }

    pub fn from_json_str(input: &str) -> Result<Self> {
        Ok(serde_json::from_str(input)?)
    }

    pub fn to_json(&self) -> Result<String> {
        Ok(serde_json::to_string(self)?)
    }
}

/// Minimal lookup trait so the first gumpla-pad skeleton can use SQLite,
/// an in-memory map, or a test fixture without changing gumlang.
pub trait SourceRegistry {
    fn get_source(&self, source_id: &str) -> Result<Option<SourceMetadata>>;
}

#[derive(Debug, Default, Clone)]
pub struct MemorySourceRegistry {
    sources: std::collections::BTreeMap<String, SourceMetadata>,
}

impl MemorySourceRegistry {
    pub fn insert(&mut self, source: SourceMetadata) {
        self.sources.insert(source.source_id.clone(), source);
    }
}

impl SourceRegistry for MemorySourceRegistry {
    fn get_source(&self, source_id: &str) -> Result<Option<SourceMetadata>> {
        Ok(self.sources.get(source_id).cloned())
    }
}
