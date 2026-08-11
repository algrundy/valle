use std::{collections::BTreeSet, str::FromStr};

use crate::*;
use serde::{Deserialize, Serialize};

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
    validate_system(&declarations, source, options.author_plane)?;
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
        "lane" => Ok(ManifestDeclaration::Lane(Box::new(envelope(
            metadata,
            lane_plan(declaration, source)?,
            source,
        )?))),
        "authority" => Ok(ManifestDeclaration::Authority(Box::new(envelope(
            metadata,
            authority_plan(declaration, source)?,
            source,
        )?))),
        "projector" => Ok(ManifestDeclaration::Projector(Box::new(envelope(
            metadata,
            projector_plan(declaration, source)?,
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
    Ok(SubsystemPlan {
        version: clean(required(d, "version", source)?),
        document_types: ids(
            optional(d, "document_types")
                .map(parse_list)
                .unwrap_or_default(),
            DocumentTypeId,
        ),
        fact_requirements: optional(d, "fact_requirements")
            .map(parse_list)
            .unwrap_or_default()
            .into_iter()
            .map(|value| fact_requirement(&value, d, source))
            .collect::<Result<_, _>>()?,
        external_inputs: ids(
            optional(d, "external_inputs")
                .map(parse_list)
                .unwrap_or_default(),
            ContractId,
        ),
        external_outputs: ids(
            optional(d, "external_outputs")
                .map(parse_list)
                .unwrap_or_default(),
            ContractId,
        ),
        lanes: required_list(d, "lanes", source)?,
        authorities: optional(d, "authorities")
            .map(parse_list)
            .unwrap_or_default(),
        projectors: optional(d, "projectors")
            .map(parse_list)
            .unwrap_or_default(),
        scope: parse_enum(required(d, "scope", source)?, d, source, "scope")?,
    })
}

fn lane_plan(d: &ParsedDeclaration, source: &str) -> Result<LanePlan, CompileError> {
    let engine = parse_enum(required(d, "engine", source)?, d, source, "engine")?;
    let components = optional(d, "components")
        .map(parse_list)
        .unwrap_or_default()
        .into_iter()
        .map(|value| component_binding(&value, d, source))
        .collect::<Result<Vec<_>, _>>()?;
    if engine == LaneEngine::Vact && components.is_empty() {
        return Err(error(
            d,
            source,
            "Vact lanes require at least one component",
        ));
    }
    if engine == LaneEngine::Vnet && !components.is_empty() {
        return Err(error(
            d,
            source,
            "Vnet lanes cannot declare Vact components",
        ));
    }
    let minimum_replicas = parse_positive(d, "minimum_replicas", 1, source)?;
    let maximum_replicas = parse_positive(d, "maximum_replicas", minimum_replicas, source)?;
    if maximum_replicas < minimum_replicas {
        return Err(error(
            d,
            source,
            "maximum_replicas is less than minimum_replicas",
        ));
    }
    let audit_subject = clean(required(d, "audit_subject", source)?);
    validate_subject(&audit_subject, d, source, "audit_subject")?;
    Ok(LanePlan {
        subsystem: clean(required(d, "subsystem", source)?),
        class: parse_enum(required(d, "class", source)?, d, source, "class")?,
        engine,
        components,
        accepts: ids(required_list(d, "accepts", source)?, ContractId),
        emits: ids(required_list(d, "emits", source)?, ContractId),
        minimum_replicas,
        maximum_replicas,
        concurrency: parse_positive(d, "concurrency", 1, source)?,
        ordering: ordering(required(d, "ordering", source)?, d, source)?,
        resources: optional(d, "resources")
            .map(parse_list)
            .unwrap_or_default()
            .into_iter()
            .map(|value| resource_grant(&value, d, source))
            .collect::<Result<_, _>>()?,
        routes: optional(d, "routes")
            .map(parse_list)
            .unwrap_or_default()
            .into_iter()
            .map(|value| document_route(&value, d, source))
            .collect::<Result<_, _>>()?,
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

fn authority_plan(d: &ParsedDeclaration, source: &str) -> Result<AuthorityPlan, CompileError> {
    let audit_subject = clean(required(d, "audit_subject", source)?);
    validate_subject(&audit_subject, d, source, "audit_subject")?;
    Ok(AuthorityPlan {
        subsystem: clean(required(d, "subsystem", source)?),
        authority_kind: parse_enum(required(d, "kind", source)?, d, source, "kind")?,
        accepts: ids(required_list(d, "accepts", source)?, ContractId),
        emits: ids(required_list(d, "emits", source)?, ContractId),
        partition_by: parse_enum(
            required(d, "partition_by", source)?,
            d,
            source,
            "partition_by",
        )?,
        partitions: parse_positive(d, "partitions", 1, source)?,
        owns: clean(required(d, "owns", source)?),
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

fn projector_plan(d: &ParsedDeclaration, source: &str) -> Result<ProjectorPlan, CompileError> {
    let audit_subject = clean(required(d, "audit_subject", source)?);
    validate_subject(&audit_subject, d, source, "audit_subject")?;
    Ok(ProjectorPlan {
        subsystem: clean(required(d, "subsystem", source)?),
        engine: parse_enum(required(d, "engine", source)?, d, source, "engine")?,
        accepts: ids(required_list(d, "accepts", source)?, ContractId),
        owns: clean(required(d, "owns", source)?),
        partitions: parse_positive(d, "partitions", 1, source)?,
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

fn fact_requirement(
    value: &str,
    d: &ParsedDeclaration,
    source: &str,
) -> Result<FactRequirementPlan, CompileError> {
    let (predicate, rest) = value.split_once("=>").ok_or_else(|| {
        error(
            d,
            source,
            "fact requirements use `predicate=>value_type:minimum_evidence`",
        )
    })?;
    let (value_type, evidence) = rest
        .rsplit_once(':')
        .ok_or_else(|| error(d, source, "fact requirement is missing minimum evidence"))?;
    let minimum_evidence = parse_number(evidence.trim(), d, source, "minimum evidence")?;
    if minimum_evidence == 0 {
        return Err(error(d, source, "minimum evidence must be positive"));
    }
    Ok(FactRequirementPlan {
        predicate: clean(predicate),
        value_type: parse_enum(value_type.trim(), d, source, "fact value type")?,
        minimum_evidence,
    })
}

fn ordering(
    value: &str,
    d: &ParsedDeclaration,
    source: &str,
) -> Result<OrderingPlan, CompileError> {
    let value = clean(value);
    if value == "unordered" {
        return Ok(OrderingPlan::Unordered);
    }
    let (key, partitions) = value.split_once(':').ok_or_else(|| {
        error(
            d,
            source,
            "ordering uses `unordered` or `partition_key:partitions`",
        )
    })?;
    let partitions = parse_number(partitions, d, source, "ordering partitions")?;
    if partitions == 0 {
        return Err(error(d, source, "ordering partitions must be positive"));
    }
    Ok(OrderingPlan::Partitioned {
        key: parse_enum(key, d, source, "ordering key")?,
        partitions,
    })
}

fn resource_grant(
    value: &str,
    d: &ParsedDeclaration,
    source: &str,
) -> Result<ResourceGrant, CompileError> {
    let (resource, access) = value
        .split_once("=>")
        .ok_or_else(|| error(d, source, "resource grants use `resource=>access`"))?;
    Ok(ResourceGrant {
        resource: clean(resource),
        access: parse_enum(access.trim(), d, source, "resource access")?,
    })
}

fn document_route(
    value: &str,
    d: &ParsedDeclaration,
    source: &str,
) -> Result<DocumentRoute, CompileError> {
    let (document_type, component) = value
        .split_once("=>")
        .ok_or_else(|| error(d, source, "routes use `document_type=>component@version`"))?;
    Ok(DocumentRoute {
        document_type: DocumentTypeId(clean(document_type)),
        component: component_binding(component, d, source)?,
    })
}

fn validate_system(
    declarations: &[ManifestDeclaration],
    source: &str,
    plane: AuthorPlane,
) -> Result<(), CompileError> {
    if plane != AuthorPlane::System {
        return Ok(());
    }
    let subsystem_ids = declarations
        .iter()
        .filter_map(|declaration| match declaration {
            ManifestDeclaration::Subsystem(value) => Some(value.id.as_str()),
            _ => None,
        })
        .collect::<BTreeSet<_>>();
    for declaration in declarations {
        let referenced = match declaration {
            ManifestDeclaration::Lane(value) => Some((
                value.id.as_str(),
                value.plan.subsystem.as_str(),
                value.source_location.offset,
            )),
            ManifestDeclaration::Authority(value) => Some((
                value.id.as_str(),
                value.plan.subsystem.as_str(),
                value.source_location.offset,
            )),
            ManifestDeclaration::Projector(value) => Some((
                value.id.as_str(),
                value.plan.subsystem.as_str(),
                value.source_location.offset,
            )),
            _ => None,
        };
        if let Some((id, subsystem, offset)) = referenced {
            if !subsystem_ids.contains(subsystem) {
                return Err(CompileError::new(
                    format!("node `{id}` references unknown subsystem `{subsystem}`"),
                    source,
                    offset,
                ));
            }
        }
    }
    let subsystems = declarations
        .iter()
        .filter_map(|declaration| match declaration {
            ManifestDeclaration::Subsystem(value) => Some(value.as_ref()),
            _ => None,
        })
        .collect::<Vec<_>>();
    for subsystem in subsystems {
        let lanes = declarations
            .iter()
            .filter_map(|declaration| match declaration {
                ManifestDeclaration::Lane(value) if value.plan.subsystem == subsystem.id => {
                    Some(value.as_ref())
                }
                _ => None,
            })
            .collect::<Vec<_>>();
        let authorities = declarations
            .iter()
            .filter_map(|declaration| match declaration {
                ManifestDeclaration::Authority(value) if value.plan.subsystem == subsystem.id => {
                    Some(value.as_ref())
                }
                _ => None,
            })
            .collect::<Vec<_>>();
        let projectors = declarations
            .iter()
            .filter_map(|declaration| match declaration {
                ManifestDeclaration::Projector(value) if value.plan.subsystem == subsystem.id => {
                    Some(value.as_ref())
                }
                _ => None,
            })
            .collect::<Vec<_>>();
        check_members(
            "lane",
            &subsystem.plan.lanes,
            lanes.iter().map(|value| value.id.as_str()),
            source,
            subsystem.source_location.offset,
        )?;
        check_members(
            "authority",
            &subsystem.plan.authorities,
            authorities.iter().map(|value| value.id.as_str()),
            source,
            subsystem.source_location.offset,
        )?;
        check_members(
            "projector",
            &subsystem.plan.projectors,
            projectors.iter().map(|value| value.id.as_str()),
            source,
            subsystem.source_location.offset,
        )?;

        let documents = subsystem
            .plan
            .document_types
            .iter()
            .map(|value| value.0.as_str())
            .collect::<BTreeSet<_>>();
        for lane in &lanes {
            for route in &lane.plan.routes {
                if !documents.contains(route.document_type.0.as_str()) {
                    return Err(CompileError::new(
                        format!(
                            "lane `{}` routes undeclared document type `{}`",
                            lane.id, route.document_type.0
                        ),
                        source,
                        lane.source_location.offset,
                    ));
                }
                if !lane.plan.components.contains(&route.component) {
                    return Err(CompileError::new(
                        format!(
                            "lane `{}` routes to a component outside its allowlist",
                            lane.id
                        ),
                        source,
                        lane.source_location.offset,
                    ));
                }
            }
        }

        let mut produced = subsystem
            .plan
            .external_inputs
            .iter()
            .map(|value| value.0.clone())
            .collect::<BTreeSet<_>>();
        let mut consumed = BTreeSet::new();
        for lane in &lanes {
            produced.extend(lane.plan.emits.iter().map(|value| value.0.clone()));
            consumed.extend(lane.plan.accepts.iter().map(|value| value.0.clone()));
        }
        for authority in &authorities {
            produced.extend(authority.plan.emits.iter().map(|value| value.0.clone()));
            consumed.extend(authority.plan.accepts.iter().map(|value| value.0.clone()));
        }
        for projector in &projectors {
            consumed.extend(projector.plan.accepts.iter().map(|value| value.0.clone()));
        }
        for contract in consumed.difference(&produced) {
            return Err(CompileError::new(
                format!(
                    "contract `{contract}` is consumed but never produced or declared external"
                ),
                source,
                subsystem.source_location.offset,
            ));
        }
        let external_outputs = subsystem
            .plan
            .external_outputs
            .iter()
            .map(|value| value.0.clone())
            .collect::<BTreeSet<_>>();
        for contract in produced.difference(&consumed) {
            if !external_outputs.contains(contract)
                && !subsystem
                    .plan
                    .external_inputs
                    .iter()
                    .any(|value| value.0 == *contract)
            {
                return Err(CompileError::new(
                    format!(
                        "contract `{contract}` is produced but has no consumer or external output"
                    ),
                    source,
                    subsystem.source_location.offset,
                ));
            }
        }
        let mut owners = BTreeSet::new();
        for (id, resource) in authorities
            .iter()
            .map(|value| (&value.id, &value.plan.owns))
            .chain(projectors.iter().map(|value| (&value.id, &value.plan.owns)))
        {
            if !owners.insert(resource) {
                return Err(CompileError::new(
                    format!("resource `{resource}` has multiple writers; conflict at `{id}`"),
                    source,
                    subsystem.source_location.offset,
                ));
            }
        }
    }
    Ok(())
}

fn check_members<'a>(
    kind: &str,
    declared: &[String],
    actual: impl Iterator<Item = &'a str>,
    source: &str,
    offset: usize,
) -> Result<(), CompileError> {
    let declared = declared.iter().map(String::as_str).collect::<BTreeSet<_>>();
    let actual = actual.collect::<BTreeSet<_>>();
    if declared != actual {
        return Err(CompileError::new(
            format!(
                "subsystem {kind} membership does not match declarations: expected {declared:?}, found {actual:?}"
            ),
            source,
            offset,
        ));
    }
    Ok(())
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
                | "subsystem"
                | "lane"
                | "authority"
                | "projector"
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
    format!("blake3:{}", blake3::hash(bytes).to_hex())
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
        "lane" => &[Capability::DeploySubsystem, Capability::EmitAuditEvents],
        "authority" => &[Capability::WriteAuthority],
        "projector" => &[Capability::ManageProjections],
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
        ManifestDeclaration::Lane(value) => value.capabilities.clone(),
        ManifestDeclaration::Authority(value) => value.capabilities.clone(),
        ManifestDeclaration::Projector(value) => value.capabilities.clone(),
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
impl_enum_parse!(AuditFailurePolicy, {"required"=>AuditFailurePolicy::Required,"best_effort"=>AuditFailurePolicy::BestEffort});
impl_enum_parse!(LaneClass, {"target"=>LaneClass::Target,"enrichment"=>LaneClass::Enrichment});
impl_enum_parse!(LaneEngine, {"vnet"=>LaneEngine::Vnet,"vact"=>LaneEngine::Vact});
impl_enum_parse!(PartitionKey, {"target_id"=>PartitionKey::TargetId,"document_id"=>PartitionKey::DocumentId,"subject_entity_id"=>PartitionKey::SubjectEntityId,"root_entity_id"=>PartitionKey::RootEntityId});
impl_enum_parse!(ResourceAccess, {"read"=>ResourceAccess::Read,"append_content_addressed"=>ResourceAccess::AppendContentAddressed});
impl_enum_parse!(AuthorityKind, {"facts"=>AuthorityKind::Facts,"relationships"=>AuthorityKind::Relationships,"entities"=>AuthorityKind::Entities,"documents"=>AuthorityKind::Documents});
impl_enum_parse!(ProjectionEngine, {"clickhouse"=>ProjectionEngine::Clickhouse,"tantivy"=>ProjectionEngine::Tantivy});
impl_enum_parse!(QueryField, {"subject"=>QueryField::Subject,"predicate"=>QueryField::Predicate,"value"=>QueryField::Value,"unit"=>QueryField::Unit,"period_start"=>QueryField::PeriodStart,"period_end"=>QueryField::PeriodEnd,"instant_at"=>QueryField::InstantAt,"filed_at"=>QueryField::FiledAt,"observed_at"=>QueryField::ObservedAt,"source"=>QueryField::Source});
impl_enum_parse!(FilterOperator, {"equal"=>FilterOperator::Equal,"not_equal"=>FilterOperator::NotEqual,"greater_than"=>FilterOperator::GreaterThan,"greater_or_equal"=>FilterOperator::GreaterOrEqual,"less_than"=>FilterOperator::LessThan,"less_or_equal"=>FilterOperator::LessOrEqual,"contains"=>FilterOperator::Contains,"in"=>FilterOperator::In});
impl_enum_parse!(SortDirection, {"ascending"=>SortDirection::Ascending,"descending"=>SortDirection::Descending,"asc"=>SortDirection::Ascending,"desc"=>SortDirection::Descending});
impl_enum_parse!(ComparisonCalculation, {"difference"=>ComparisonCalculation::Difference,"percent_change"=>ComparisonCalculation::PercentChange,"ratio"=>ComparisonCalculation::Ratio});
