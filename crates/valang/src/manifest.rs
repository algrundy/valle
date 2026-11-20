use crate::{
    compiler::{AuthorPlane, LanguageProfile},
    error::SourceLocation,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
pub use valle_core::plans::{
    ReplicaElasticity, ReplicaPolicy, RuntimeLane, RuntimePolicy, ScaleToZeroPolicy,
};
pub use valle_core::world::ComponentStorage;

pub const MANIFEST_SCHEMA_VERSION: u32 = 6;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ValangManifest {
    pub schema_version: u32,
    pub profile: LanguageProfile,
    pub author_plane: AuthorPlane,
    pub source_digest: String,
    pub manifest_digest: String,
    /// Inert world-state components (schema v3 concept). Unchanged since v4 —
    /// neither example this schema was built against declares one inline,
    /// and the redefinition gives "component" a different, executable
    /// meaning that isn't wired up yet. See `BlueprintRef`/`SystemManifest`
    /// for the parts of the redefinition that *are* implemented.
    pub components: Vec<ComponentManifest>,
    pub systems: Vec<SystemManifest>,
    pub worlds: Vec<WorldManifest>,
    pub queries: Vec<QueryManifest>,
    pub searches: Vec<SearchManifest>,
    pub fact_mutations: Vec<FactMutationManifest>,
}

/// A reference to a blueprint or fact, optionally pinned to a version —
/// `tracked-company` (unversioned, e.g. an `on`/`reads` trigger) or
/// `annual-revenue@1.0.0` (versioned, e.g. a fact a system writes or a
/// world declares). Kept as one type rather than two so call sites that
/// accept either don't need parallel plumbing.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct BlueprintRef {
    pub name: String,
    pub version: Option<String>,
}

impl BlueprintRef {
    pub fn unversioned(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            version: None,
        }
    }

    pub fn versioned(name: impl Into<String>, version: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            version: Some(version.into()),
        }
    }

    pub fn render(&self) -> String {
        match &self.version {
            Some(version) => format!("{}@{version}", self.name),
            None => self.name.clone(),
        }
    }
}

/// A resolvable, JSON-safe stand-in for the parser's `Value`, used for
/// freeform configuration maps (`with`, `rules`, fact `identity`/`values`)
/// whose keys are not fixed by this compiler. Kept distinct from `Value`
/// on purpose: `Value` is a parser implementation detail, `ConfigValue` is
/// the stable manifest contract — the same separation `query.rs` already
/// draws between the parser's AST and `QueryManifest`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ConfigValue {
    Text(String),
    Int(i64),
    Bool(bool),
    List(Vec<ConfigValue>),
    Object(BTreeMap<String, ConfigValue>),
    /// A decimal literal such as `12.5`. Ordered after `Int` so an integer
    /// JSON token deserializes as `Int`, and after the container shapes so it
    /// never shadows them. Manifests without decimals serialize unchanged.
    Float(FiniteF64),
}

/// A finite `f64` with total equality, so configuration containing decimals
/// can live in `Eq` manifests and digest deterministically.
///
/// `NaN` and infinities are unrepresentable (they have no JSON or Valang
/// spelling), and `-0.0` is normalized to `0.0` so equal values always share
/// one bit pattern.
#[derive(Debug, Clone, Copy)]
pub struct FiniteF64(f64);

impl FiniteF64 {
    pub fn new(value: f64) -> Option<Self> {
        value
            .is_finite()
            .then_some(Self(if value == 0.0 { 0.0 } else { value }))
    }

    pub fn get(self) -> f64 {
        self.0
    }

    /// Valang source spelling: always contains a decimal point and never an
    /// exponent, matching the grammar's `float` rule. Rust's `Display` gives
    /// the shortest text that parses back to the same bits.
    pub fn to_source(self) -> String {
        let text = self.0.to_string();
        if text.contains('.') {
            text
        } else {
            format!("{text}.0")
        }
    }
}

impl PartialEq for FiniteF64 {
    fn eq(&self, other: &Self) -> bool {
        self.0.to_bits() == other.0.to_bits()
    }
}

impl Eq for FiniteF64 {}

impl Serialize for FiniteF64 {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_f64(self.0)
    }
}

impl<'de> Deserialize<'de> for FiniteF64 {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = f64::deserialize(deserializer)?;
        Self::new(value).ok_or_else(|| serde::de::Error::custom("number must be finite"))
    }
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

/// A user-configured installation of one Virgil-supplied component —
/// `system` in the redefined language. `uses` names the signed component
/// release; everything else configures how this particular installation
/// participates in its world.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SystemManifest {
    pub id: String,
    pub version: String,
    /// Whether this installation participates in a pooled system runner
    /// or owns a resident service runner. Source keyword: `lane`.
    #[serde(default)]
    pub runtime_lane: RuntimeLane,
    /// The signed component release this system installs, e.g.
    /// `virgil:sec-edgar-target@1.0.0`.
    pub uses: BlueprintRef,
    /// Descriptive classification (`target`, `extractor`, `fact-compiler`,
    /// `indexer`, ...). Metadata for tooling/observability only — the
    /// runtime does not branch on it.
    pub role: Option<String>,
    /// Events that wake this system.
    pub on: Vec<String>,
    /// State an entity must (`all`), may (`any`), or must not (`none`)
    /// possess before this system runs.
    pub r#match: ComponentQueryManifest,
    pub reads: Vec<BlueprintRef>,
    pub writes: Vec<BlueprintRef>,
    /// The permitted execution pool (`network`, `documents`, `facts`,
    /// `search`, ...). Source keyword is `run-on`.
    pub run_on: String,
    /// Mapping between component ports and world blueprints/facts.
    pub bind: BTreeMap<String, BlueprintRef>,
    /// Ordinary component configuration. Deployment/scaling policy does not
    /// belong here — see `runtime`.
    pub with: BTreeMap<String, ConfigValue>,
    /// Valled's deployment policy: worker concurrency and the permitted
    /// replica range. Source keyword: `runtime`. Defaults to a fixed
    /// one-replica runtime when omitted.
    #[serde(default)]
    pub runtime: RuntimePolicy,
    /// User-authored fact compilation rules. Interpreted by the
    /// platform-provided fact compiler, not by this compiler — accepted
    /// and preserved verbatim, not validated for meaning.
    pub rules: BTreeMap<String, ConfigValue>,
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

/// A world owns versioned systems, blueprints, and facts, and is the unit
/// the compiler derives an execution graph from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorldManifest {
    pub id: String,
    pub version: String,
    pub systems: Vec<SystemBinding>,
    /// Fact definitions this world owns, e.g. `annual-revenue@1.0.0`.
    pub facts: Vec<BlueprintRef>,
    pub scope: Scope,
    /// Explicitly authored event routes between systems bound by this world.
    /// Empty unless the world declares `routes` — dispatch authority is never
    /// inferred from incidental `reads`/`writes`.
    ///
    /// Skipped when empty so adding this field does not change the serialized
    /// bytes (and therefore the manifest digest) of a world without routes.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub routes: Vec<RouteManifest>,
    /// Producer outputs this world opts into workspace page indexing.
    /// Empty (and skipped, so older digests are unchanged) unless the world
    /// declares `page-index`; nothing is indexed by default.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub page_index: Vec<PageIndexManifest>,
    pub configuration: BTreeMap<String, ConfigValue>,
    pub digest: String,
    pub source_location: SourceLocation,
}

/// One authored route: a source system's output contract delivered to a
/// target system's input, within a single world. This is dispatch authority,
/// not component configuration — it never lands in `configuration`.
///
/// A route deliberately carries no transport detail. The NATS subject is
/// derived by Valled from the deployment id and the resolved target runner;
/// an author cannot name a subject.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RouteManifest {
    /// Stable, world-unique identifier for this route.
    pub id: String,
    /// Source system id, as bound by this world.
    pub from: String,
    /// Target system id, as bound by this world.
    pub to: String,
    /// The contract carried by this route: written by `from`, read by `to`.
    pub contract: BlueprintRef,
    #[serde(default)]
    pub delivery: RouteDelivery,
    /// For a route into a catalog transform service: the definition id each
    /// routed job runs. Valled pins its active revision when it admits the job.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transform: Option<String>,
}

/// The only output contract a world can opt into page indexing.
pub const PAGE_INDEX_CONTRACT: &str = "document-text-v1";

/// One authored page-index opt-in: `from` names a system bound by this world
/// and `contract` the output of it whose completed results may be indexed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PageIndexManifest {
    pub from: String,
    pub contract: String,
}

/// How a route's messages are delivered to the target.
///
/// `dedupe` is the author's explicit statement that the target is guarded
/// against repeated identical work, which is what makes a routing cycle
/// admissible at all.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum RouteDelivery {
    #[default]
    Direct,
    Dedupe,
}

impl RouteDelivery {
    pub fn keyword(self) -> &'static str {
        match self {
            Self::Direct => "direct",
            Self::Dedupe => "dedupe",
        }
    }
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

/// Canonicalized query-plane request. Stable contract, not the parser's
/// AST — safe to serialize across the API boundary.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QueryManifest {
    pub id: String,
    pub world: String,
    /// Facts/blueprints this query reads (`all: [annual-revenue@1.0.0]`).
    pub targets: Vec<BlueprintRef>,
    pub predicates: Vec<QueryPredicate>,
    pub select: Vec<String>,
    pub order_by: Vec<QueryOrder>,
    pub limit: u32,
    pub digest: String,
    pub source_location: SourceLocation,
}

/// Search-plane request: ranked text retrieval through a declared index.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchManifest {
    pub id: String,
    pub world: String,
    pub index: String,
    pub text: String,
    pub filters: Vec<QueryPredicate>,
    pub select: Vec<String>,
    pub limit: u32,
    pub digest: String,
    pub source_location: SourceLocation,
}

/// Facts-plane request: a user-controlled fact mutation. Corrections are
/// revisions, never overwrites — `action` names which kind.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FactMutationManifest {
    pub id: String,
    pub world: String,
    pub action: FactAction,
    /// The fact definition this mutates, e.g. `annual-revenue@1.0.0`.
    pub fact: BlueprintRef,
    pub identity: BTreeMap<String, ConfigValue>,
    /// Present for `assert`/`supersede`; empty for `retract`.
    pub values: BTreeMap<String, ConfigValue>,
    pub evidence: Option<String>,
    pub reason: Option<String>,
    pub digest: String,
    pub source_location: SourceLocation,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FactAction {
    Assert,
    Supersede,
    Retract,
}

impl FactAction {
    pub fn keyword(self) -> &'static str {
        match self {
            Self::Assert => "assert",
            Self::Supersede => "supersede",
            Self::Retract => "retract",
        }
    }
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
            "version", "uses", "lane", "role", "on", "match", "reads", "writes", "run-on", "bind",
            "with", "rules", "runtime",
        ]
        .into_iter()
        .collect(),
        "world" => [
            "version",
            "systems",
            "facts",
            "scope",
            "routes",
            "page-index",
        ]
        .into_iter()
        .collect(),
        "query" => ["world", "all", "where", "select", "order-by", "limit"]
            .into_iter()
            .collect(),
        "search" => ["world", "index", "text", "filters", "select", "limit"]
            .into_iter()
            .collect(),
        "facts" => [
            "world",
            "assert",
            "supersede",
            "retract",
            "identity",
            "values",
            "evidence",
            "reason",
        ]
        .into_iter()
        .collect(),
        _ => BTreeSet::new(),
    }
}
