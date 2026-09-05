use crate::{
    compiler::{AuthorPlane, LanguageProfile},
    error::SourceLocation,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
pub use valle_core::ecs::ComponentStorage;

pub const MANIFEST_SCHEMA_VERSION: u32 = 3;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ValangManifest {
    pub schema_version: u32,
    pub profile: LanguageProfile,
    pub author_plane: AuthorPlane,
    pub source_digest: String,
    pub manifest_digest: String,
    pub components: Vec<ComponentManifest>,
    pub systems: Vec<SystemManifest>,
    pub worlds: Vec<WorldManifest>,
    pub queries: Vec<QueryManifest>,
}

/// An inert, typed data component. Executable fields intentionally do not
/// exist here; behavior belongs to `SystemManifest`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ComponentManifest {
    pub id: String,
    pub version: String,
    pub schema: String,
    pub storage: ComponentStorage,
    pub configuration: BTreeMap<String, String>,
    pub digest: String,
    pub source_location: SourceLocation,
}

/// Executable behavior and its statically declared ECS access contract.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SystemManifest {
    pub id: String,
    pub version: String,
    pub implementation: String,
    pub abi: Option<String>,
    pub query: ComponentQueryManifest,
    pub reads: Vec<String>,
    pub writes: Vec<String>,
    pub runner: String,
    pub configuration: BTreeMap<String, String>,
    pub digest: String,
    pub source_location: SourceLocation,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ComponentQueryManifest {
    pub all: Vec<String>,
    pub any: Vec<String>,
    pub none: Vec<String>,
    pub changed: Vec<String>,
}

/// A world owns tram identities, their data components, and the systems that
/// are permitted to execute against them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorldManifest {
    pub id: String,
    pub version: String,
    pub systems: Vec<SystemBinding>,
    pub scope: Scope,
    pub configuration: BTreeMap<String, String>,
    pub digest: String,
    pub source_location: SourceLocation,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SystemBinding {
    pub system: String,
    pub version: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Scope {
    Public,
    Tenant,
    PublicOrTenant,
}

/// Canonicalized frontend query. This is a stable contract, not the parser's
/// AST, and is safe to serialize across the API boundary.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QueryManifest {
    pub id: String,
    pub world: String,
    pub components: ComponentQueryManifest,
    pub predicates: Vec<QueryPredicate>,
    pub select: Vec<String>,
    pub order_by: Vec<QueryOrder>,
    pub limit: u32,
    pub digest: String,
    pub source_location: SourceLocation,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QueryPredicate {
    pub component: String,
    pub field: String,
    pub operator: QueryOperator,
    pub value: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QueryOperator {
    Eq,
    NotEq,
    GreaterThan,
    GreaterOrEqual,
    LessThan,
    LessOrEqual,
    Contains,
    Prefix,
}

impl QueryOperator {
    pub fn token(self) -> &'static str {
        match self {
            Self::Eq => "eq",
            Self::NotEq => "not_eq",
            Self::GreaterThan => "gt",
            Self::GreaterOrEqual => "gte",
            Self::LessThan => "lt",
            Self::LessOrEqual => "lte",
            Self::Contains => "contains",
            Self::Prefix => "prefix",
        }
    }

    pub(crate) fn parse(value: &str) -> Option<Self> {
        match value {
            "eq" => Some(Self::Eq),
            "not_eq" => Some(Self::NotEq),
            "gt" => Some(Self::GreaterThan),
            "gte" => Some(Self::GreaterOrEqual),
            "lt" => Some(Self::LessThan),
            "lte" => Some(Self::LessOrEqual),
            "contains" => Some(Self::Contains),
            "prefix" => Some(Self::Prefix),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QueryOrder {
    pub field: String,
    pub direction: SortDirection,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SortDirection {
    Ascending,
    Descending,
}

pub(crate) fn digest(bytes: &[u8]) -> String {
    format!("blake3:{}", blake3::hash(bytes).to_hex())
}

pub(crate) fn known_fields(kind: &str) -> BTreeSet<&'static str> {
    match kind {
        "component" => ["version", "schema", "storage"].into_iter().collect(),
        "system" => [
            "version",
            "implements",
            "abi",
            "all",
            "any",
            "none",
            "changed",
            "reads",
            "writes",
            "runner",
        ]
        .into_iter()
        .collect(),
        "world" => ["version", "systems", "scope"].into_iter().collect(),
        "query" => [
            "world", "all", "any", "none", "changed", "where", "select", "order_by", "limit",
        ]
        .into_iter()
        .collect(),
        _ => BTreeSet::new(),
    }
}
