use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::{
    compiler::{AuthorPlane, LanguageProfile},
    error::SourceLocation,
};

pub const MANIFEST_SCHEMA_VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VirlangManifest {
    pub schema_version: u32,
    pub profile: LanguageProfile,
    pub author_plane: AuthorPlane,
    pub source_digest: String,
    pub manifest_digest: String,
    pub declarations: Vec<ManifestDeclaration>,
    pub required_capabilities: BTreeSet<Capability>,
}

impl VirlangManifest {
    pub fn find(&self, id: &str) -> Option<&ManifestDeclaration> {
        self.declarations
            .iter()
            .find(|declaration| declaration.id == id)
    }

    pub fn subsystem(&self) -> Option<&ManifestDeclaration> {
        self.declarations
            .iter()
            .find(|declaration| declaration.kind == DeclarationKind::Subsystem)
    }

    pub fn declarations_of(
        &self,
        kind: DeclarationKind,
    ) -> impl Iterator<Item = &ManifestDeclaration> {
        self.declarations
            .iter()
            .filter(move |declaration| declaration.kind == kind)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManifestDeclaration {
    pub id: String,
    pub kind: DeclarationKind,
    pub revision: u32,
    pub digest: String,
    pub dependencies: BTreeSet<String>,
    pub capabilities: BTreeSet<Capability>,
    pub fields: BTreeMap<String, FieldValue>,
    pub source_location: SourceLocation,
}

impl ManifestDeclaration {
    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn text(&self, name: &str) -> Option<&str> {
        match self.fields.get(name) {
            Some(FieldValue::Text(value)) => Some(value),
            _ => None,
        }
    }

    pub fn list(&self, name: &str) -> Option<&[String]> {
        match self.fields.get(name) {
            Some(FieldValue::List(value)) => Some(value),
            _ => None,
        }
    }

    pub fn number(&self, name: &str) -> Option<u32> {
        match self.fields.get(name) {
            Some(FieldValue::Number(value)) => Some(*value),
            _ => None,
        }
    }

    pub fn boolean(&self, name: &str) -> Option<bool> {
        match self.fields.get(name) {
            Some(FieldValue::Boolean(value)) => Some(*value),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum FieldValue {
    Text(String),
    Number(u32),
    Boolean(bool),
    List(Vec<String>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeclarationKind {
    Source,
    Component,
    Flow,
    Extract,
    Fact,
    Projection,
    Query,
    Compare,
    Upload,
    Assert,
    Subsystem,
    Lane,
    Authority,
    Projector,
}

impl DeclarationKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Source => "source",
            Self::Component => "component",
            Self::Flow => "flow",
            Self::Extract => "extract",
            Self::Fact => "fact",
            Self::Projection => "projection",
            Self::Query => "query",
            Self::Compare => "compare",
            Self::Upload => "upload",
            Self::Assert => "assert",
            Self::Subsystem => "subsystem",
            Self::Lane => "lane",
            Self::Authority => "authority",
            Self::Projector => "projector",
        }
    }

    pub(crate) fn from_keyword(value: &str) -> Self {
        match value {
            "source" => Self::Source,
            "component" => Self::Component,
            "flow" => Self::Flow,
            "extract" => Self::Extract,
            "fact" => Self::Fact,
            "projection" => Self::Projection,
            "query" => Self::Query,
            "compare" => Self::Compare,
            "upload" => Self::Upload,
            "assert" => Self::Assert,
            "subsystem" => Self::Subsystem,
            "lane" => Self::Lane,
            "authority" => Self::Authority,
            "projector" => Self::Projector,
            _ => unreachable!("Pest accepts only known declaration kinds"),
        }
    }

    pub(crate) fn capabilities(self) -> &'static [Capability] {
        match self {
            Self::Source => &[],
            Self::Component => &[Capability::ResolveComponent],
            Self::Flow => &[Capability::AcquireDocument],
            Self::Extract => &[Capability::ExtractCandidates],
            Self::Fact => &[Capability::ComposeFacts],
            Self::Projection | Self::Projector => &[Capability::ManageProjections],
            Self::Query => &[Capability::QueryEvidence],
            Self::Compare => &[Capability::CompareEvidence],
            Self::Upload => &[Capability::AcceptUpload],
            Self::Assert => &[Capability::RecordAssertion],
            Self::Subsystem | Self::Lane => {
                &[Capability::DeploySubsystem, Capability::EmitAuditEvents]
            }
            Self::Authority => &[Capability::WriteAuthority],
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Capability {
    AcquireDocument,
    ExtractCandidates,
    ComposeFacts,
    ManageProjections,
    QueryEvidence,
    CompareEvidence,
    AcceptUpload,
    RecordAssertion,
    ResolveComponent,
    DeploySubsystem,
    EmitAuditEvents,
    WriteAuthority,
}
