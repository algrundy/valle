use crate::{
    compiler::{AuthorPlane, LanguageProfile},
    error::SourceLocation,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

pub const MANIFEST_SCHEMA_VERSION: u32 = 2;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VirlangManifest {
    pub schema_version: u32,
    pub profile: LanguageProfile,
    pub author_plane: AuthorPlane,
    pub source_digest: String,
    pub manifest_digest: String,
    pub components: Vec<ComponentManifest>,
    pub subsystems: Vec<SubsystemManifest>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ComponentManifest {
    pub id: String,
    pub component_type: ComponentType,
    pub version: String,
    pub implementation: String,
    pub abi: Option<String>,
    pub accepts: Vec<String>,
    pub emits: Vec<String>,
    pub reads: Vec<String>,
    pub writes: Vec<String>,
    pub configuration: BTreeMap<String, String>,
    pub digest: String,
    pub source_location: SourceLocation,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ComponentType {
    Worker,
    Fact,
    Authority,
    Projection,
}
impl ComponentType {
    pub fn folder(self) -> &'static str {
        match self {
            Self::Worker => "workers",
            Self::Fact => "facts",
            Self::Authority => "authorities",
            Self::Projection => "projections",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubsystemManifest {
    pub id: String,
    pub subsystem_type: SubsystemType,
    pub version: String,
    pub components: Vec<ComponentBinding>,
    pub document_types: Vec<String>,
    pub external_inputs: Vec<String>,
    pub external_outputs: Vec<String>,
    pub scope: Scope,
    pub configuration: BTreeMap<String, String>,
    pub digest: String,
    pub source_location: SourceLocation,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SubsystemType {
    Processing,
    Enrichment,
    Projection,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Scope {
    Public,
    Tenant,
    PublicOrTenant,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ComponentBinding {
    pub folder: String,
    pub component: String,
    pub version: String,
}

pub(crate) fn digest(bytes: &[u8]) -> String {
    format!("blake3:{}", blake3::hash(bytes).to_hex())
}
pub(crate) fn known_fields(kind: &str) -> BTreeSet<&'static str> {
    if kind == "component" {
        [
            "type",
            "version",
            "implements",
            "abi",
            "accepts",
            "emits",
            "reads",
            "writes",
        ]
        .into_iter()
        .collect()
    } else {
        [
            "type",
            "version",
            "components",
            "document_types",
            "external_inputs",
            "external_outputs",
            "scope",
        ]
        .into_iter()
        .collect()
    }
}
