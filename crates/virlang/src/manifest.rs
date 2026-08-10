use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use crate::{AuthorPlane, LanguageProfile, SourceLocation};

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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "manifest", rename_all = "snake_case")]
pub enum ManifestDeclaration {
    Source(Box<DeclarationManifest<SourcePlan>>),
    Component(Box<DeclarationManifest<ComponentPlan>>),
    Flow(Box<DeclarationManifest<FlowPlan>>),
    Extract(Box<DeclarationManifest<ExtractPlan>>),
    Fact(Box<DeclarationManifest<FactPlan>>),
    Projection(Box<DeclarationManifest<ProjectionPlan>>),
    Query(Box<DeclarationManifest<QueryPlan>>),
    Compare(Box<DeclarationManifest<ComparePlan>>),
    Upload(Box<DeclarationManifest<UploadPlan>>),
    Assert(Box<DeclarationManifest<AssertionPlan>>),
    Subsystem(Box<DeclarationManifest<SubsystemPlan>>),
    Lane(Box<DeclarationManifest<LanePlan>>),
    Authority(Box<DeclarationManifest<AuthorityPlan>>),
    Projector(Box<DeclarationManifest<ProjectorPlan>>),
}

impl ManifestDeclaration {
    pub fn id(&self) -> &str {
        match self {
            Self::Source(value) => &value.id,
            Self::Component(value) => &value.id,
            Self::Flow(value) => &value.id,
            Self::Extract(value) => &value.id,
            Self::Fact(value) => &value.id,
            Self::Projection(value) => &value.id,
            Self::Query(value) => &value.id,
            Self::Compare(value) => &value.id,
            Self::Upload(value) => &value.id,
            Self::Assert(value) => &value.id,
            Self::Subsystem(value) => &value.id,
            Self::Lane(value) => &value.id,
            Self::Authority(value) => &value.id,
            Self::Projector(value) => &value.id,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeclarationManifest<P> {
    pub id: String,
    pub revision: u32,
    pub digest: String,
    pub dependencies: BTreeSet<String>,
    pub capabilities: BTreeSet<Capability>,
    pub plan: P,
    pub source_location: SourceLocation,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourcePlan {
    pub class: EvidenceClass,
    pub jurisdiction: Option<String>,
    pub trust: TrustClass,
    pub catalog_key: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EvidenceClass {
    Regulatory,
    Government,
    Court,
    Company,
    Journalism,
    Industry,
    Research,
    WebArchive,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TrustClass {
    Authoritative,
    FirstParty,
    Independent,
    Assertion,
    Signal,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ComponentPlan {
    pub implementation: ComponentContractId,
    pub version: Option<String>,
    pub abi: Option<String>,
    pub accepts: Vec<ContractId>,
    pub emits: Vec<ContractId>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubsystemPlan {
    pub version: String,
    pub document_types: Vec<DocumentTypeId>,
    pub fact_requirements: Vec<FactRequirementPlan>,
    pub external_inputs: Vec<ContractId>,
    pub external_outputs: Vec<ContractId>,
    pub lanes: Vec<String>,
    pub authorities: Vec<String>,
    pub projectors: Vec<String>,
    pub scope: SubsystemScope,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FactRequirementPlan {
    pub predicate: String,
    pub value_type: ValueType,
    pub minimum_evidence: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LanePlan {
    pub subsystem: String,
    pub class: LaneClass,
    pub engine: LaneEngine,
    pub components: Vec<ComponentBinding>,
    pub accepts: Vec<ContractId>,
    pub emits: Vec<ContractId>,
    pub minimum_replicas: u32,
    pub maximum_replicas: u32,
    pub concurrency: u32,
    pub ordering: OrderingPlan,
    pub resources: Vec<ResourceGrant>,
    pub routes: Vec<DocumentRoute>,
    pub audit: AuditPlan,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LaneClass {
    Target,
    Enrichment,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LaneEngine {
    Vnet,
    Vact,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum OrderingPlan {
    Unordered,
    Partitioned { key: PartitionKey, partitions: u32 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PartitionKey {
    TargetId,
    DocumentId,
    SubjectEntityId,
    RootEntityId,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResourceGrant {
    pub resource: String,
    pub access: ResourceAccess,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ResourceAccess {
    Read,
    AppendContentAddressed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocumentRoute {
    pub document_type: DocumentTypeId,
    pub component: ComponentBinding,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuthorityPlan {
    pub subsystem: String,
    pub authority_kind: AuthorityKind,
    pub accepts: Vec<ContractId>,
    pub emits: Vec<ContractId>,
    pub partition_by: PartitionKey,
    pub partitions: u32,
    pub owns: String,
    pub audit: AuditPlan,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuthorityKind {
    Facts,
    Relationships,
    Entities,
    Documents,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectorPlan {
    pub subsystem: String,
    pub engine: ProjectionEngine,
    pub accepts: Vec<ContractId>,
    pub owns: String,
    pub partitions: u32,
    pub audit: AuditPlan,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProjectionEngine {
    Clickhouse,
    Tantivy,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ComponentBinding {
    pub component: ComponentId,
    pub version: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SubsystemScope {
    Public,
    Tenant,
    PublicOrTenant,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuditPlan {
    pub sink: AuditSinkPlan,
    pub failure_policy: AuditFailurePolicy,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AuditSinkPlan {
    Snoop { subject: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuditFailurePolicy {
    Required,
    BestEffort,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FlowPlan {
    pub source: SourceId,
    pub component: ComponentId,
    pub document_type: DocumentTypeId,
    pub schedule: Option<ScheduleIntent>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExtractPlan {
    pub accepts: DocumentContract,
    pub decoder: DecoderId,
    pub segmenter: Option<SegmenterId>,
    pub analyzers: Vec<AnalyzerId>,
    pub emits: Vec<CandidateTypeId>,
    pub evidence: EvidencePolicy,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocumentContract {
    pub document_type: DocumentTypeId,
    pub formats: Vec<DocumentFormat>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DocumentFormat {
    Html,
    Pdf,
    Text,
    Csv,
    Tsv,
    Json,
    Xml,
    Xbrl,
    Xlsx,
    Parquet,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EvidencePolicy {
    pub require_document: bool,
    pub require_location: bool,
    pub preserve_coordinates: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FactPlan {
    pub accepts: CandidateTypeId,
    pub predicate: PredicateRef,
    pub subject: SubjectMapping,
    pub value: ValueMapping,
    pub temporal: TemporalMapping,
    pub evidence: EvidenceRequirements,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PredicateRef {
    pub id: PredicateId,
    pub revision: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubjectMapping {
    pub entity_type: EntityTypeId,
    pub key: FieldRef,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ValueMapping {
    pub value: FieldRef,
    pub unit: Option<FieldRef>,
    pub value_type: ValueType,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ValueType {
    Text,
    Integer,
    Decimal,
    Boolean,
    Date,
    Timestamp,
    Entity,
    Money,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct TemporalMapping {
    pub period_start: Option<FieldRef>,
    pub period_end: Option<FieldRef>,
    pub instant_at: Option<FieldRef>,
    pub filed_at: Option<FieldRef>,
    pub observed_at: Option<FieldRef>,
    pub accepted_at: Option<FieldRef>,
    pub supersedes: Option<FieldRef>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EvidenceRequirements {
    pub document: FieldRef,
    pub location: FieldRef,
    pub source_fields: Vec<FieldRef>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectionPlan {
    pub from: FactSetId,
    pub dimensions: Vec<FieldRef>,
    pub measures: Vec<Measure>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Measure {
    pub field: FieldRef,
    pub aggregation: Aggregation,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Aggregation {
    Count,
    Sum,
    Min,
    Max,
    Average,
    AnyLast,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QueryPlan {
    pub corpus: CorpusSelector,
    pub predicates: Vec<PredicateSelector>,
    pub filters: Vec<BoundedFilter>,
    pub ordering: Vec<QueryOrdering>,
    pub limit: BoundedLimit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CorpusSelector {
    Public,
    Private,
    Combined,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PredicateSelector {
    pub predicate: PredicateRef,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BoundedFilter {
    pub field: QueryField,
    pub operator: FilterOperator,
    pub value: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QueryField {
    Subject,
    Predicate,
    Value,
    Unit,
    PeriodStart,
    PeriodEnd,
    InstantAt,
    FiledAt,
    ObservedAt,
    Source,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FilterOperator {
    Equal,
    NotEqual,
    GreaterThan,
    GreaterOrEqual,
    LessThan,
    LessOrEqual,
    Contains,
    In,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QueryOrdering {
    pub field: QueryField,
    pub direction: SortDirection,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SortDirection {
    Ascending,
    Descending,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct BoundedLimit(pub u32);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ComparePlan {
    pub left: QueryId,
    pub right: QueryId,
    pub match_on: Vec<QueryField>,
    pub calculation: ComparisonCalculation,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ComparisonCalculation {
    Difference,
    PercentChange,
    Ratio,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UploadPlan {
    pub document: UploadBinding,
    pub extract: ExtractionSelection,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "selection", content = "value", rename_all = "snake_case")]
pub enum ExtractionSelection {
    Automatic,
    Named(ExtractId),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AssertionPlan {
    pub subject: EntityRef,
    pub predicate: PredicateRef,
    pub value: String,
    pub evidence: Vec<EvidenceRef>,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct SourceId(pub String);
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct ComponentId(pub String);
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct ComponentContractId(pub String);
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct ContractId(pub String);
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct DocumentTypeId(pub String);
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct DecoderId(pub String);
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct SegmenterId(pub String);
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct AnalyzerId(pub String);
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct CandidateTypeId(pub String);
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct PredicateId(pub String);
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct EntityTypeId(pub String);
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct FieldRef(pub String);
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct FactSetId(pub String);
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct QueryId(pub String);
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct ExtractId(pub String);
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct UploadBinding(pub String);
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct EntityRef(pub String);
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct EvidenceRef(pub String);
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct ScheduleIntent(pub String);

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
