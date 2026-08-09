use std::{collections::BTreeSet, str::FromStr};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LanguageProfile {
    Virgil,
    Felix,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuthorPlane {
    System,
    Workspace,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CompileOptions {
    pub profile: LanguageProfile,
    pub author_plane: AuthorPlane,
}

impl CompileOptions {
    pub const fn system(profile: LanguageProfile) -> Self {
        Self {
            profile,
            author_plane: AuthorPlane::System,
        }
    }
    pub const fn workspace(profile: LanguageProfile) -> Self {
        Self {
            profile,
            author_plane: AuthorPlane::Workspace,
        }
    }
}

pub fn compile(source: &str, options: CompileOptions) -> Result<VirlangManifest, CompileError> {
    let parsed = parse(source)?;
    let mut ids = BTreeSet::new();
    let mut declarations = Vec::with_capacity(parsed.declarations.len());
    let mut required_capabilities = BTreeSet::new();
    for declaration in parsed.declarations {
        if !ids.insert(declaration.name.clone()) {
            return Err(error(
                &declaration,
                source,
                format!("duplicate declaration `{}`", declaration.name),
            ));
        }
        validate_plane(&declaration, options.author_plane, source)?;
        validate_profile(&declaration, options.profile, source)?;
        let manifest = lower(&declaration, source)?;
        required_capabilities.extend(declaration_capabilities(&manifest));
        declarations.push(manifest);
    }
    let source_digest = digest(source.as_bytes());
    let unsigned = serde_json::to_vec(&(
        MANIFEST_SCHEMA_VERSION,
        options.profile,
        options.author_plane,
        &source_digest,
        &declarations,
        &required_capabilities,
    ))
    .map_err(|cause| {
        CompileError::new(format!("could not serialize manifest: {cause}"), source, 0)
    })?;
    Ok(VirlangManifest {
        schema_version: MANIFEST_SCHEMA_VERSION,
        profile: options.profile,
        author_plane: options.author_plane,
        source_digest,
        manifest_digest: digest(&unsigned),
        declarations,
        required_capabilities,
    })
}

fn lower(
    declaration: &ParsedDeclaration,
    source: &str,
) -> Result<ManifestDeclaration, CompileError> {
    let metadata = metadata(declaration, source)?;
    match declaration.kind.as_str() {
        "source" => Ok(ManifestDeclaration::Source(Box::new(envelope(
            metadata,
            source_plan(declaration, source)?,
            source,
        )?))),
        "component" => Ok(ManifestDeclaration::Component(Box::new(envelope(
            metadata,
            component_plan(declaration, source)?,
            source,
        )?))),
        "flow" => Ok(ManifestDeclaration::Flow(Box::new(envelope(
            metadata,
            flow_plan(declaration, source)?,
            source,
        )?))),
        "extract" => Ok(ManifestDeclaration::Extract(Box::new(envelope(
            metadata,
            extract_plan(declaration, source)?,
            source,
        )?))),
        "fact" => Ok(ManifestDeclaration::Fact(Box::new(envelope(
            metadata,
            fact_plan(declaration, source)?,
            source,
        )?))),
        "projection" => Ok(ManifestDeclaration::Projection(Box::new(envelope(
            metadata,
            projection_plan(declaration, source)?,
            source,
        )?))),
        "query" => Ok(ManifestDeclaration::Query(Box::new(envelope(
            metadata,
            query_plan(declaration, source)?,
            source,
        )?))),
        "compare" => Ok(ManifestDeclaration::Compare(Box::new(envelope(
            metadata,
            compare_plan(declaration, source)?,
            source,
        )?))),
        "upload" => Ok(ManifestDeclaration::Upload(Box::new(envelope(
            metadata,
            upload_plan(declaration, source)?,
            source,
        )?))),
        "assert" => Ok(ManifestDeclaration::Assert(Box::new(envelope(
            metadata,
            assertion_plan(declaration, source)?,
            source,
        )?))),
        "subsystem" => Ok(ManifestDeclaration::Subsystem(Box::new(envelope(
            metadata,
            subsystem_plan(declaration, source)?,
            source,
        )?))),
        other => Err(error(
            declaration,
            source,
            format!("unknown declaration kind `{other}`"),
        )),
    }
}

#[derive(Clone)]
struct Metadata {
    id: String,
    revision: u32,
    dependencies: BTreeSet<String>,
    capabilities: BTreeSet<Capability>,
    source_location: SourceLocation,
}

fn metadata(declaration: &ParsedDeclaration, source: &str) -> Result<Metadata, CompileError> {
    let revision = optional(declaration, "revision").map_or(Ok(1), |value| {
        parse_number(value, declaration, source, "revision")
    })?;
    if revision == 0 {
        return Err(error(declaration, source, "revision must be positive"));
    }
    Ok(Metadata {
        id: declaration.name.clone(),
        revision,
        dependencies: optional(declaration, "depends_on")
            .map(parse_list)
            .unwrap_or_default()
            .into_iter()
            .collect(),
        capabilities: kind_capabilities(&declaration.kind),
        source_location: declaration.location,
    })
}

fn envelope<P: Serialize>(
    metadata: Metadata,
    plan: P,
    source: &str,
) -> Result<DeclarationManifest<P>, CompileError> {
    let encoded = serde_json::to_vec(&(
        &metadata.id,
        metadata.revision,
        &metadata.dependencies,
        &metadata.capabilities,
        &plan,
    ))
    .map_err(|cause| {
        CompileError::new(
            format!("could not serialize declaration: {cause}"),
            source,
            metadata.source_location.offset,
        )
    })?;
    Ok(DeclarationManifest {
        id: metadata.id,
        revision: metadata.revision,
        digest: digest(&encoded),
        dependencies: metadata.dependencies,
        capabilities: metadata.capabilities,
        plan,
        source_location: metadata.source_location,
    })
}

fn source_plan(d: &ParsedDeclaration, source: &str) -> Result<SourcePlan, CompileError> {
    Ok(SourcePlan {
        class: parse_enum(required(d, "class", source)?, d, source, "class")?,
        jurisdiction: optional(d, "jurisdiction").map(clean),
        trust: parse_enum(required(d, "trust", source)?, d, source, "trust")?,
        catalog_key: clean(optional(d, "catalog_key").unwrap_or(&d.name)),
    })
}

fn component_plan(d: &ParsedDeclaration, source: &str) -> Result<ComponentPlan, CompileError> {
    Ok(ComponentPlan {
        implementation: ComponentContractId(clean(required(d, "implements", source)?)),
        version: optional(d, "version").map(clean),
        abi: optional(d, "abi").map(clean),
        accepts: optional(d, "accepts")
            .map(parse_list)
            .unwrap_or_default()
            .into_iter()
            .map(ContractId)
            .collect(),
        emits: ids(required_list(d, "emits", source)?, ContractId),
    })
}

fn subsystem_plan(d: &ParsedDeclaration, source: &str) -> Result<SubsystemPlan, CompileError> {
    let replicas = parse_positive(d, "replicas", 1, source)?;
    let concurrency = parse_positive(d, "concurrency", 1, source)?;
    let consumes = required_list(d, "consumes", source)?
        .into_iter()
        .map(|value| topology_binding(&value, d, source, "consumes"))
        .collect::<Result<Vec<_>, _>>()?;
    let produces = required_list(d, "produces", source)?
        .into_iter()
        .map(|value| topology_binding(&value, d, source, "produces"))
        .collect::<Result<Vec<_>, _>>()?;
    let pipeline = required_list(d, "pipeline", source)?
        .into_iter()
        .map(|value| component_binding(&value, d, source))
        .collect::<Result<Vec<_>, _>>()?;
    let audit_subject = clean(required(d, "audit_subject", source)?);
    validate_subject(&audit_subject, d, source, "audit_subject")?;
    Ok(SubsystemPlan {
        worker: WorkerRuntime(clean(required(d, "worker", source)?)),
        replicas,
        concurrency,
        consumes,
        produces,
        pipeline,
        resources: WorkerResources {
            memory_bytes: parse_positive(d, "memory_bytes", 256 * 1024 * 1024, source)?,
            cpu_millis: parse_positive(d, "cpu_millis", 1000, source)?,
            artifact_cache_bytes: parse_positive(
                d,
                "artifact_cache_bytes",
                256 * 1024 * 1024,
                source,
            )?,
            compiled_cache_bytes: parse_positive(
                d,
                "compiled_cache_bytes",
                256 * 1024 * 1024,
                source,
            )?,
        },
        scope: parse_enum(required(d, "scope", source)?, d, source, "scope")?,
        audit: AuditPlan {
            sink: AuditSinkPlan::Snoop {
                subject: audit_subject,
            },
            failure_policy: parse_enum(
                required(d, "audit_failure", source)?,
                d,
                source,
                "audit_failure",
            )?,
        },
    })
}

fn topology_binding(
    value: &str,
    d: &ParsedDeclaration,
    source: &str,
    field: &str,
) -> Result<TopologyBinding, CompileError> {
    let (subject, contract) = value.split_once("=>").ok_or_else(|| {
        error(
            d,
            source,
            format!("`{field}` entries use `subject=>contract`"),
        )
    })?;
    let subject = clean(subject);
    let contract = clean(contract);
    validate_subject(&subject, d, source, field)?;
    if contract.is_empty() {
        return Err(error(d, source, format!("`{field}` contract is empty")));
    }
    Ok(TopologyBinding {
        subject,
        contract: ContractId(contract),
    })
}

fn component_binding(
    value: &str,
    d: &ParsedDeclaration,
    source: &str,
) -> Result<ComponentBinding, CompileError> {
    let (component, version) = value.rsplit_once('@').ok_or_else(|| {
        error(
            d,
            source,
            "pipeline components require an explicit `@version`",
        )
    })?;
    if component.trim().is_empty() || version.trim().is_empty() {
        return Err(error(d, source, "pipeline component or version is empty"));
    }
    Ok(ComponentBinding {
        component: ComponentId(clean(component)),
        version: clean(version),
    })
}

fn validate_subject(
    value: &str,
    d: &ParsedDeclaration,
    source: &str,
    field: &str,
) -> Result<(), CompileError> {
    if value.is_empty()
        || value.split('.').any(|segment| {
            segment.is_empty()
                || !segment
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
        })
    {
        return Err(error(
            d,
            source,
            format!("`{field}` contains an unsafe subject"),
        ));
    }
    Ok(())
}

fn parse_positive<T>(
    d: &ParsedDeclaration,
    name: &str,
    default: T,
    source: &str,
) -> Result<T, CompileError>
where
    T: FromStr + PartialEq + Default,
{
    let value =
        optional(d, name).map_or(Ok(default), |value| parse_number(value, d, source, name))?;
    if value == T::default() {
        Err(error(d, source, format!("`{name}` must be positive")))
    } else {
        Ok(value)
    }
}

fn flow_plan(d: &ParsedDeclaration, source: &str) -> Result<FlowPlan, CompileError> {
    Ok(FlowPlan {
        source: SourceId(clean(required(d, "source", source)?)),
        component: ComponentId(clean(required(d, "component", source)?)),
        document_type: DocumentTypeId(clean(required(d, "document_type", source)?)),
        schedule: optional(d, "schedule").map(|value| ScheduleIntent(clean(value))),
    })
}

fn extract_plan(d: &ParsedDeclaration, source: &str) -> Result<ExtractPlan, CompileError> {
    Ok(ExtractPlan {
        accepts: DocumentContract {
            document_type: DocumentTypeId(clean(required(d, "accepts", source)?)),
            formats: optional(d, "formats")
                .map(parse_list)
                .unwrap_or_default()
                .into_iter()
                .map(|value| parse_enum(&value, d, source, "formats"))
                .collect::<Result<_, _>>()?,
        },
        decoder: DecoderId(clean(required(d, "decoder", source)?)),
        segmenter: optional(d, "segmenter").map(|value| SegmenterId(clean(value))),
        analyzers: optional(d, "analyzers")
            .map(parse_list)
            .unwrap_or_default()
            .into_iter()
            .map(AnalyzerId)
            .collect(),
        emits: ids(required_list(d, "emits", source)?, CandidateTypeId),
        evidence: EvidencePolicy {
            require_document: optional_bool(d, "require_document", true, source)?,
            require_location: optional_bool(d, "require_location", true, source)?,
            preserve_coordinates: optional_bool(d, "preserve_coordinates", true, source)?,
        },
    })
}

fn fact_plan(d: &ParsedDeclaration, source: &str) -> Result<FactPlan, CompileError> {
    let temporal = TemporalMapping {
        period_start: field(d, "period_start"),
        period_end: field(d, "period_end"),
        instant_at: field(d, "instant_at"),
        filed_at: field(d, "filed_at"),
        observed_at: field(d, "observed_at"),
        accepted_at: field(d, "accepted_at"),
        supersedes: field(d, "supersedes"),
    };
    if temporal.period_start.is_some() != temporal.period_end.is_some() {
        return Err(error(
            d,
            source,
            "period_start and period_end must be mapped together",
        ));
    }
    Ok(FactPlan {
        accepts: CandidateTypeId(clean(required(d, "from", source)?)),
        predicate: parse_predicate(required(d, "predicate", source)?, d, source)?,
        subject: SubjectMapping {
            entity_type: EntityTypeId(clean(required(d, "subject_type", source)?)),
            key: FieldRef(clean(required(d, "subject_key", source)?)),
        },
        value: ValueMapping {
            value: FieldRef(clean(required(d, "value", source)?)),
            unit: field(d, "unit"),
            value_type: parse_enum(required(d, "value_type", source)?, d, source, "value_type")?,
        },
        temporal,
        evidence: EvidenceRequirements {
            document: FieldRef(clean(required(d, "evidence_document", source)?)),
            location: FieldRef(clean(required(d, "evidence_location", source)?)),
            source_fields: optional(d, "evidence_fields")
                .map(parse_list)
                .unwrap_or_default()
                .into_iter()
                .map(FieldRef)
                .collect(),
        },
    })
}

fn projection_plan(d: &ParsedDeclaration, source: &str) -> Result<ProjectionPlan, CompileError> {
    let measures = optional(d, "measures")
        .map(parse_list)
        .unwrap_or_default()
        .into_iter()
        .map(|item| {
            let (field, aggregation) = item
                .split_once(':')
                .ok_or_else(|| error(d, source, "measures use `field:aggregation`"))?;
            Ok(Measure {
                field: FieldRef(clean(field)),
                aggregation: parse_enum(aggregation, d, source, "measures")?,
            })
        })
        .collect::<Result<_, CompileError>>()?;
    Ok(ProjectionPlan {
        from: FactSetId(clean(required(d, "from", source)?)),
        dimensions: optional(d, "dimensions")
            .map(parse_list)
            .unwrap_or_default()
            .into_iter()
            .map(FieldRef)
            .collect(),
        measures,
    })
}

fn query_plan(d: &ParsedDeclaration, source: &str) -> Result<QueryPlan, CompileError> {
    let predicates = required_list(d, "predicates", source)?
        .into_iter()
        .map(|value| {
            Ok(PredicateSelector {
                predicate: parse_predicate(&value, d, source)?,
            })
        })
        .collect::<Result<_, CompileError>>()?;
    let filters = optional(d, "filters")
        .map(parse_list)
        .unwrap_or_default()
        .into_iter()
        .map(|item| {
            let pieces = item.splitn(3, ':').collect::<Vec<_>>();
            if pieces.len() != 3 {
                return Err(error(d, source, "filters use `field:operator:value`"));
            }
            Ok(BoundedFilter {
                field: parse_enum(pieces[0], d, source, "filters")?,
                operator: parse_enum(pieces[1], d, source, "filters")?,
                value: clean(pieces[2]),
            })
        })
        .collect::<Result<_, CompileError>>()?;
    let ordering = optional(d, "order_by")
        .map(parse_list)
        .unwrap_or_default()
        .into_iter()
        .map(|item| {
            let (field, direction) = item
                .split_once(':')
                .ok_or_else(|| error(d, source, "order_by uses `field:direction`"))?;
            Ok(QueryOrdering {
                field: parse_enum(field, d, source, "order_by")?,
                direction: parse_enum(direction, d, source, "order_by")?,
            })
        })
        .collect::<Result<_, CompileError>>()?;
    let limit =
        optional(d, "limit").map_or(Ok(100), |value| parse_number(value, d, source, "limit"))?;
    if limit == 0 || limit > 10_000 {
        return Err(error(d, source, "query limit must be between 1 and 10000"));
    }
    Ok(QueryPlan {
        corpus: parse_enum(required(d, "corpus", source)?, d, source, "corpus")?,
        predicates,
        filters,
        ordering,
        limit: BoundedLimit(limit),
    })
}

fn compare_plan(d: &ParsedDeclaration, source: &str) -> Result<ComparePlan, CompileError> {
    Ok(ComparePlan {
        left: QueryId(clean(required(d, "left", source)?)),
        right: QueryId(clean(required(d, "right", source)?)),
        match_on: required_list(d, "match_on", source)?
            .into_iter()
            .map(|value| parse_enum(&value, d, source, "match_on"))
            .collect::<Result<_, _>>()?,
        calculation: parse_enum(
            required(d, "calculation", source)?,
            d,
            source,
            "calculation",
        )?,
    })
}

fn upload_plan(d: &ParsedDeclaration, source: &str) -> Result<UploadPlan, CompileError> {
    let selection = clean(required(d, "extract", source)?);
    Ok(UploadPlan {
        document: UploadBinding(clean(required(d, "document", source)?)),
        extract: if selection == "automatic" {
            ExtractionSelection::Automatic
        } else {
            ExtractionSelection::Named(ExtractId(selection))
        },
    })
}

fn assertion_plan(d: &ParsedDeclaration, source: &str) -> Result<AssertionPlan, CompileError> {
    Ok(AssertionPlan {
        subject: EntityRef(clean(required(d, "subject", source)?)),
        predicate: parse_predicate(required(d, "predicate", source)?, d, source)?,
        value: clean(required(d, "value", source)?),
        evidence: ids(required_list(d, "evidence", source)?, EvidenceRef),
    })
}

fn validate_plane(
    d: &ParsedDeclaration,
    plane: AuthorPlane,
    source: &str,
) -> Result<(), CompileError> {
    let allowed = match plane {
        AuthorPlane::System => matches!(
            d.kind.as_str(),
            "source"
                | "component"
                | "flow"
                | "extract"
                | "fact"
                | "projection"
                | "query"
                | "compare"
                | "subsystem"
        ),
        AuthorPlane::Workspace => {
            matches!(d.kind.as_str(), "query" | "compare" | "upload" | "assert")
        }
    };
    if allowed {
        Ok(())
    } else {
        Err(error(
            d,
            source,
            format!(
                "`{}` is not permitted in the {plane:?} authoring plane",
                d.kind
            ),
        ))
    }
}

fn validate_profile(
    d: &ParsedDeclaration,
    profile: LanguageProfile,
    source: &str,
) -> Result<(), CompileError> {
    if profile == LanguageProfile::Felix
        && !matches!(d.kind.as_str(), "source" | "component" | "flow" | "extract")
    {
        return Err(error(
            d,
            source,
            format!("`{}` has no Felix profile contract yet", d.kind),
        ));
    }
    Ok(())
}

fn required<'a>(
    d: &'a ParsedDeclaration,
    name: &str,
    source: &str,
) -> Result<&'a str, CompileError> {
    d.fields
        .get(name)
        .map(String::as_str)
        .ok_or_else(|| error(d, source, format!("`{}` requires field `{name}`", d.kind)))
}
fn optional<'a>(d: &'a ParsedDeclaration, name: &str) -> Option<&'a str> {
    d.fields.get(name).map(String::as_str)
}
fn required_list(
    d: &ParsedDeclaration,
    name: &str,
    source: &str,
) -> Result<Vec<String>, CompileError> {
    let values = parse_list(required(d, name, source)?);
    if values.is_empty() {
        Err(error(d, source, format!("`{name}` cannot be empty")))
    } else {
        Ok(values)
    }
}
fn parse_list(value: &str) -> Vec<String> {
    value
        .trim()
        .trim_start_matches('[')
        .trim_end_matches(']')
        .split(',')
        .map(clean)
        .filter(|item| !item.is_empty())
        .collect()
}
fn clean(value: &str) -> String {
    value.trim().trim_matches('"').to_owned()
}
fn field(d: &ParsedDeclaration, name: &str) -> Option<FieldRef> {
    optional(d, name).map(|value| FieldRef(clean(value)))
}
fn ids<T>(values: Vec<String>, constructor: impl Fn(String) -> T) -> Vec<T> {
    values.into_iter().map(constructor).collect()
}
fn optional_bool(
    d: &ParsedDeclaration,
    name: &str,
    default: bool,
    source: &str,
) -> Result<bool, CompileError> {
    optional(d, name).map_or(Ok(default), |value| {
        value
            .parse()
            .map_err(|_| error(d, source, format!("`{name}` must be true or false")))
    })
}
fn parse_number<T: FromStr>(
    value: &str,
    d: &ParsedDeclaration,
    source: &str,
    name: &str,
) -> Result<T, CompileError> {
    value
        .parse()
        .map_err(|_| error(d, source, format!("`{name}` has an invalid number")))
}
fn parse_enum<T: FromStr>(
    value: &str,
    d: &ParsedDeclaration,
    source: &str,
    name: &str,
) -> Result<T, CompileError> {
    T::from_str(&clean(value)).map_err(|_| {
        error(
            d,
            source,
            format!("unsupported `{name}` value `{}`", clean(value)),
        )
    })
}
fn parse_predicate(
    value: &str,
    d: &ParsedDeclaration,
    source: &str,
) -> Result<PredicateRef, CompileError> {
    let value = clean(value);
    let (id, revision) = value
        .rsplit_once('@')
        .ok_or_else(|| error(d, source, "predicates require an explicit `@revision`"))?;
    let revision = parse_number(revision, d, source, "predicate revision")?;
    if revision == 0 {
        return Err(error(d, source, "predicate revision must be positive"));
    }
    Ok(PredicateRef {
        id: PredicateId(id.to_owned()),
        revision,
    })
}
fn error(d: &ParsedDeclaration, source: &str, message: impl Into<String>) -> CompileError {
    CompileError::new(message, source, d.location.offset)
}
fn digest(bytes: &[u8]) -> String {
    format!("sha256:{:x}", Sha256::digest(bytes))
}

fn kind_capabilities(kind: &str) -> BTreeSet<Capability> {
    let values: &[Capability] = match kind {
        "source" => &[],
        "component" => &[Capability::ResolveComponent],
        "flow" => &[Capability::AcquireDocument],
        "extract" => &[Capability::ExtractCandidates],
        "fact" => &[Capability::ComposeFacts],
        "projection" => &[Capability::ManageProjections],
        "query" => &[Capability::QueryEvidence],
        "compare" => &[Capability::CompareEvidence],
        "upload" => &[Capability::AcceptUpload],
        "assert" => &[Capability::RecordAssertion],
        "subsystem" => &[Capability::DeploySubsystem, Capability::EmitAuditEvents],
        _ => &[],
    };
    values.iter().copied().collect()
}

fn declaration_capabilities(declaration: &ManifestDeclaration) -> BTreeSet<Capability> {
    match declaration {
        ManifestDeclaration::Source(value) => value.capabilities.clone(),
        ManifestDeclaration::Component(value) => value.capabilities.clone(),
        ManifestDeclaration::Flow(value) => value.capabilities.clone(),
        ManifestDeclaration::Extract(value) => value.capabilities.clone(),
        ManifestDeclaration::Fact(value) => value.capabilities.clone(),
        ManifestDeclaration::Projection(value) => value.capabilities.clone(),
        ManifestDeclaration::Query(value) => value.capabilities.clone(),
        ManifestDeclaration::Compare(value) => value.capabilities.clone(),
        ManifestDeclaration::Upload(value) => value.capabilities.clone(),
        ManifestDeclaration::Assert(value) => value.capabilities.clone(),
        ManifestDeclaration::Subsystem(value) => value.capabilities.clone(),
    }
}

macro_rules! impl_enum_parse {
    ($type:ty, {$($text:literal => $variant:expr),+ $(,)?}) => { impl FromStr for $type { type Err = (); fn from_str(value: &str) -> Result<Self, Self::Err> { match value { $($text => Ok($variant),)+ _ => Err(()) } } } };
}

impl_enum_parse!(EvidenceClass, {"regulatory"=>EvidenceClass::Regulatory,"government"=>EvidenceClass::Government,"court"=>EvidenceClass::Court,"company"=>EvidenceClass::Company,"journalism"=>EvidenceClass::Journalism,"industry"=>EvidenceClass::Industry,"research"=>EvidenceClass::Research,"web_archive"=>EvidenceClass::WebArchive});
impl_enum_parse!(TrustClass, {"authoritative"=>TrustClass::Authoritative,"first_party"=>TrustClass::FirstParty,"independent"=>TrustClass::Independent,"assertion"=>TrustClass::Assertion,"signal"=>TrustClass::Signal});
impl_enum_parse!(DocumentFormat, {"html"=>DocumentFormat::Html,"pdf"=>DocumentFormat::Pdf,"text"=>DocumentFormat::Text,"csv"=>DocumentFormat::Csv,"tsv"=>DocumentFormat::Tsv,"json"=>DocumentFormat::Json,"xml"=>DocumentFormat::Xml,"xbrl"=>DocumentFormat::Xbrl,"xlsx"=>DocumentFormat::Xlsx,"parquet"=>DocumentFormat::Parquet});
impl_enum_parse!(ValueType, {"text"=>ValueType::Text,"integer"=>ValueType::Integer,"decimal"=>ValueType::Decimal,"boolean"=>ValueType::Boolean,"date"=>ValueType::Date,"timestamp"=>ValueType::Timestamp,"entity"=>ValueType::Entity,"money"=>ValueType::Money});
impl_enum_parse!(Aggregation, {"count"=>Aggregation::Count,"sum"=>Aggregation::Sum,"min"=>Aggregation::Min,"max"=>Aggregation::Max,"average"=>Aggregation::Average,"any_last"=>Aggregation::AnyLast});
impl_enum_parse!(CorpusSelector, {"public"=>CorpusSelector::Public,"private"=>CorpusSelector::Private,"combined"=>CorpusSelector::Combined});
impl_enum_parse!(SubsystemScope, {"public"=>SubsystemScope::Public,"tenant"=>SubsystemScope::Tenant,"public_or_tenant"=>SubsystemScope::PublicOrTenant});
impl_enum_parse!(AuditFailurePolicy, {"fail_closed"=>AuditFailurePolicy::FailClosed,"buffer"=>AuditFailurePolicy::Buffer,"best_effort"=>AuditFailurePolicy::BestEffort});
impl_enum_parse!(QueryField, {"subject"=>QueryField::Subject,"predicate"=>QueryField::Predicate,"value"=>QueryField::Value,"unit"=>QueryField::Unit,"period_start"=>QueryField::PeriodStart,"period_end"=>QueryField::PeriodEnd,"instant_at"=>QueryField::InstantAt,"filed_at"=>QueryField::FiledAt,"observed_at"=>QueryField::ObservedAt,"source"=>QueryField::Source});
impl_enum_parse!(FilterOperator, {"equal"=>FilterOperator::Equal,"not_equal"=>FilterOperator::NotEqual,"greater_than"=>FilterOperator::GreaterThan,"greater_or_equal"=>FilterOperator::GreaterOrEqual,"less_than"=>FilterOperator::LessThan,"less_or_equal"=>FilterOperator::LessOrEqual,"contains"=>FilterOperator::Contains,"in"=>FilterOperator::In});
impl_enum_parse!(SortDirection, {"ascending"=>SortDirection::Ascending,"descending"=>SortDirection::Descending,"asc"=>SortDirection::Ascending,"desc"=>SortDirection::Descending});
impl_enum_parse!(ComparisonCalculation, {"difference"=>ComparisonCalculation::Difference,"percent_change"=>ComparisonCalculation::PercentChange,"ratio"=>ComparisonCalculation::Ratio});
