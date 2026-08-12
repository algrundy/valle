use std::collections::{BTreeMap, BTreeSet};

use crate::{
    compiler::{AuthorPlane, CompileOptions, LanguageProfile},
    error::{CompileError, SourceLocation},
    manifest::{DeclarationKind as Kind, FieldValue, ManifestDeclaration},
};

pub(crate) fn context(
    kind: Kind,
    options: CompileOptions,
    source: &str,
    location: SourceLocation,
) -> Result<(), CompileError> {
    let allowed = match options.author_plane {
        AuthorPlane::System => matches!(
            kind,
            Kind::Source
                | Kind::Component
                | Kind::Flow
                | Kind::Extract
                | Kind::Fact
                | Kind::Projection
                | Kind::Subsystem
                | Kind::Lane
                | Kind::Authority
                | Kind::Projector
        ),
        AuthorPlane::Workspace => {
            matches!(
                kind,
                Kind::Query | Kind::Compare | Kind::Upload | Kind::Assert
            )
        }
    };
    if !allowed {
        return Err(error(
            source,
            location,
            format!(
                "`{}` is not permitted in the {:?} authoring plane",
                kind.as_str(),
                options.author_plane
            ),
        ));
    }
    if options.profile == LanguageProfile::Felix
        && !matches!(
            kind,
            Kind::Source | Kind::Component | Kind::Flow | Kind::Extract
        )
    {
        return Err(error(
            source,
            location,
            format!("`{}` has no Felix profile contract yet", kind.as_str()),
        ));
    }
    Ok(())
}

pub(crate) fn declaration(
    kind: Kind,
    id: &str,
    fields: &mut BTreeMap<String, FieldValue>,
    source: &str,
    location: SourceLocation,
) -> Result<(), CompileError> {
    defaults(kind, id, fields);
    reject_unknown(kind, fields, source, location)?;

    match kind {
        Kind::Source => {
            one_of(
                text(fields, "class", source, location)?,
                EVIDENCE_CLASSES,
                "class",
                source,
                location,
            )?;
            one_of(
                text(fields, "trust", source, location)?,
                TRUST_CLASSES,
                "trust",
                source,
                location,
            )?;
            optional_text(fields, "jurisdiction", source, location)?;
            text(fields, "catalog_key", source, location)?;
        }
        Kind::Component => {
            text(fields, "implements", source, location)?;
            optional_text(fields, "version", source, location)?;
            optional_text(fields, "abi", source, location)?;
            optional_list(fields, "accepts", source, location)?;
            nonempty_list(fields, "emits", source, location)?;
        }
        Kind::Flow => {
            for name in ["source", "component", "document_type"] {
                text(fields, name, source, location)?;
            }
            optional_text(fields, "schedule", source, location)?;
        }
        Kind::Extract => {
            for name in ["accepts", "decoder"] {
                text(fields, name, source, location)?;
            }
            enum_list(fields, "formats", DOCUMENT_FORMATS, source, location)?;
            optional_text(fields, "segmenter", source, location)?;
            optional_list(fields, "analyzers", source, location)?;
            nonempty_list(fields, "emits", source, location)?;
            for name in [
                "require_document",
                "require_location",
                "preserve_coordinates",
            ] {
                boolean(fields, name, source, location)?;
            }
        }
        Kind::Fact => validate_fact(fields, source, location)?,
        Kind::Projection => validate_projection(fields, source, location)?,
        Kind::Query => validate_query(fields, source, location)?,
        Kind::Compare => {
            for name in ["left", "right"] {
                text(fields, name, source, location)?;
            }
            enum_list(fields, "match_on", QUERY_FIELDS, source, location)?;
            one_of(
                text(fields, "calculation", source, location)?,
                &["difference", "percent_change", "ratio"],
                "calculation",
                source,
                location,
            )?;
        }
        Kind::Upload => {
            text(fields, "document", source, location)?;
            text(fields, "extract", source, location)?;
        }
        Kind::Assert => {
            text(fields, "subject", source, location)?;
            predicate(
                text(fields, "predicate", source, location)?,
                "predicate",
                source,
                location,
            )?;
            text(fields, "value", source, location)?;
            nonempty_list(fields, "evidence", source, location)?;
        }
        Kind::Subsystem => validate_subsystem(fields, source, location)?,
        Kind::Lane => validate_lane(fields, source, location)?,
        Kind::Authority => validate_authority(fields, source, location)?,
        Kind::Projector => validate_projector(fields, source, location)?,
    }
    Ok(())
}

pub(crate) fn system(
    declarations: &[ManifestDeclaration],
    plane: AuthorPlane,
    source: &str,
) -> Result<(), CompileError> {
    if plane != AuthorPlane::System {
        return Ok(());
    }

    let subsystem_ids = ids_of(declarations, Kind::Subsystem);
    for node in declarations.iter().filter(|declaration| {
        matches!(
            declaration.kind,
            Kind::Lane | Kind::Authority | Kind::Projector
        )
    }) {
        let subsystem = node.text("subsystem").expect("validated subsystem field");
        if !subsystem_ids.contains(subsystem) {
            return Err(error(
                source,
                node.source_location,
                format!(
                    "node `{}` references unknown subsystem `{subsystem}`",
                    node.id
                ),
            ));
        }
    }

    for subsystem in declarations
        .iter()
        .filter(|value| value.kind == Kind::Subsystem)
    {
        validate_subsystem_graph(subsystem, declarations, source)?;
    }
    Ok(())
}

fn validate_fact(
    fields: &BTreeMap<String, FieldValue>,
    source: &str,
    location: SourceLocation,
) -> Result<(), CompileError> {
    for name in [
        "from",
        "subject_type",
        "subject_key",
        "value",
        "value_type",
        "evidence_document",
        "evidence_location",
    ] {
        text(fields, name, source, location)?;
    }
    predicate(
        text(fields, "predicate", source, location)?,
        "predicate",
        source,
        location,
    )?;
    one_of(
        text(fields, "value_type", source, location)?,
        VALUE_TYPES,
        "value_type",
        source,
        location,
    )?;
    for name in [
        "unit",
        "period_start",
        "period_end",
        "instant_at",
        "filed_at",
        "observed_at",
        "accepted_at",
        "supersedes",
    ] {
        optional_text(fields, name, source, location)?;
    }
    if fields.contains_key("period_start") != fields.contains_key("period_end") {
        return Err(error(
            source,
            location,
            "period_start and period_end must be mapped together",
        ));
    }
    optional_list(fields, "evidence_fields", source, location)?;
    Ok(())
}

fn validate_projection(
    fields: &BTreeMap<String, FieldValue>,
    source: &str,
    location: SourceLocation,
) -> Result<(), CompileError> {
    text(fields, "from", source, location)?;
    optional_list(fields, "dimensions", source, location)?;
    for measure in optional_list(fields, "measures", source, location)?.unwrap_or_default() {
        let (field, aggregation) = split(
            measure,
            ':',
            "measures use `field:aggregation`",
            source,
            location,
        )?;
        nonempty(field, "measure field", source, location)?;
        one_of(
            aggregation,
            AGGREGATIONS,
            "measure aggregation",
            source,
            location,
        )?;
    }
    Ok(())
}

fn validate_query(
    fields: &BTreeMap<String, FieldValue>,
    source: &str,
    location: SourceLocation,
) -> Result<(), CompileError> {
    one_of(
        text(fields, "corpus", source, location)?,
        &["public", "private", "combined"],
        "corpus",
        source,
        location,
    )?;
    for value in nonempty_list(fields, "predicates", source, location)? {
        predicate(value, "predicates", source, location)?;
    }
    for value in optional_list(fields, "filters", source, location)?.unwrap_or_default() {
        let parts = value.splitn(3, ':').collect::<Vec<_>>();
        if parts.len() != 3 {
            return Err(error(
                source,
                location,
                "filters use `field:operator:value`",
            ));
        }
        one_of(parts[0], QUERY_FIELDS, "filter field", source, location)?;
        one_of(
            parts[1],
            FILTER_OPERATORS,
            "filter operator",
            source,
            location,
        )?;
        nonempty(parts[2], "filter value", source, location)?;
    }
    for value in optional_list(fields, "order_by", source, location)?.unwrap_or_default() {
        let (field, direction) = split(
            value,
            ':',
            "order_by uses `field:direction`",
            source,
            location,
        )?;
        one_of(field, QUERY_FIELDS, "order_by field", source, location)?;
        one_of(
            direction,
            &["ascending", "descending"],
            "order_by direction",
            source,
            location,
        )?;
    }
    let limit = number(fields, "limit", source, location)?;
    if !(1..=10_000).contains(&limit) {
        return Err(error(
            source,
            location,
            "query limit must be between 1 and 10000",
        ));
    }
    Ok(())
}

fn validate_subsystem(
    fields: &BTreeMap<String, FieldValue>,
    source: &str,
    location: SourceLocation,
) -> Result<(), CompileError> {
    text(fields, "version", source, location)?;
    for name in [
        "document_types",
        "external_inputs",
        "external_outputs",
        "authorities",
        "projectors",
    ] {
        optional_list(fields, name, source, location)?;
    }
    nonempty_list(fields, "lanes", source, location)?;
    for requirement in
        optional_list(fields, "fact_requirements", source, location)?.unwrap_or_default()
    {
        let (predicate, rest) = requirement.split_once("=>").ok_or_else(|| {
            error(
                source,
                location,
                "fact requirements use `predicate=>value_type:minimum_evidence`",
            )
        })?;
        nonempty(predicate, "fact predicate", source, location)?;
        let (value_type, minimum) = rest.rsplit_once(':').ok_or_else(|| {
            error(
                source,
                location,
                "fact requirement is missing minimum evidence",
            )
        })?;
        one_of(value_type, VALUE_TYPES, "fact value type", source, location)?;
        positive_text_number(minimum, "minimum evidence", source, location)?;
    }
    one_of(
        text(fields, "scope", source, location)?,
        &["public", "tenant", "public_or_tenant"],
        "scope",
        source,
        location,
    )?;
    Ok(())
}

fn validate_lane(
    fields: &BTreeMap<String, FieldValue>,
    source: &str,
    location: SourceLocation,
) -> Result<(), CompileError> {
    text(fields, "subsystem", source, location)?;
    one_of(
        text(fields, "class", source, location)?,
        &["target", "enrichment"],
        "class",
        source,
        location,
    )?;
    let engine = text(fields, "engine", source, location)?;
    one_of(engine, &["vnet", "vact"], "engine", source, location)?;
    let components = optional_list(fields, "components", source, location)?.unwrap_or_default();
    for component in components {
        component_binding(component, source, location)?;
    }
    if engine == "vact" && components.is_empty() {
        return Err(error(
            source,
            location,
            "Vact lanes require at least one component",
        ));
    }
    if engine == "vnet" && !components.is_empty() {
        return Err(error(
            source,
            location,
            "Vnet lanes cannot declare Vact components",
        ));
    }
    nonempty_list(fields, "accepts", source, location)?;
    nonempty_list(fields, "emits", source, location)?;
    let minimum = positive(fields, "minimum_replicas", source, location)?;
    let maximum = positive(fields, "maximum_replicas", source, location)?;
    if maximum < minimum {
        return Err(error(
            source,
            location,
            "maximum_replicas is less than minimum_replicas",
        ));
    }
    positive(fields, "concurrency", source, location)?;
    ordering(
        text(fields, "ordering", source, location)?,
        source,
        location,
    )?;
    for grant in optional_list(fields, "resources", source, location)?.unwrap_or_default() {
        let (resource, access) = grant
            .split_once("=>")
            .ok_or_else(|| error(source, location, "resource grants use `resource=>access`"))?;
        nonempty(resource, "resource", source, location)?;
        one_of(
            access,
            &["read", "append_content_addressed"],
            "resource access",
            source,
            location,
        )?;
    }
    for route in optional_list(fields, "routes", source, location)?.unwrap_or_default() {
        let (document, component) = route.split_once("=>").ok_or_else(|| {
            error(
                source,
                location,
                "routes use `document_type=>component@version`",
            )
        })?;
        nonempty(document, "route document type", source, location)?;
        component_binding(component, source, location)?;
    }
    audit(fields, source, location)
}

fn validate_authority(
    fields: &BTreeMap<String, FieldValue>,
    source: &str,
    location: SourceLocation,
) -> Result<(), CompileError> {
    text(fields, "subsystem", source, location)?;
    one_of(
        text(fields, "kind", source, location)?,
        &["facts", "relationships", "entities", "documents"],
        "kind",
        source,
        location,
    )?;
    nonempty_list(fields, "accepts", source, location)?;
    nonempty_list(fields, "emits", source, location)?;
    one_of(
        text(fields, "partition_by", source, location)?,
        PARTITION_KEYS,
        "partition_by",
        source,
        location,
    )?;
    positive(fields, "partitions", source, location)?;
    text(fields, "owns", source, location)?;
    audit(fields, source, location)
}

fn validate_projector(
    fields: &BTreeMap<String, FieldValue>,
    source: &str,
    location: SourceLocation,
) -> Result<(), CompileError> {
    text(fields, "subsystem", source, location)?;
    one_of(
        text(fields, "engine", source, location)?,
        &["clickhouse", "tantivy"],
        "engine",
        source,
        location,
    )?;
    nonempty_list(fields, "accepts", source, location)?;
    text(fields, "owns", source, location)?;
    positive(fields, "partitions", source, location)?;
    audit(fields, source, location)
}

fn audit(
    fields: &BTreeMap<String, FieldValue>,
    source: &str,
    location: SourceLocation,
) -> Result<(), CompileError> {
    let subject = text(fields, "audit_subject", source, location)?;
    if subject.is_empty()
        || subject.split('.').any(|segment| {
            segment.is_empty()
                || !segment
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
        })
    {
        return Err(error(
            source,
            location,
            "audit_subject contains an unsafe subject",
        ));
    }
    one_of(
        text(fields, "audit_failure", source, location)?,
        &["required", "best_effort"],
        "audit_failure",
        source,
        location,
    )
}

fn validate_subsystem_graph(
    subsystem: &ManifestDeclaration,
    declarations: &[ManifestDeclaration],
    source: &str,
) -> Result<(), CompileError> {
    let lanes = nodes_for(declarations, Kind::Lane, &subsystem.id);
    let authorities = nodes_for(declarations, Kind::Authority, &subsystem.id);
    let projectors = nodes_for(declarations, Kind::Projector, &subsystem.id);
    membership(subsystem, "lanes", &lanes, "lane", source)?;
    membership(subsystem, "authorities", &authorities, "authority", source)?;
    membership(subsystem, "projectors", &projectors, "projector", source)?;

    let documents = strings(subsystem, "document_types")
        .iter()
        .map(String::as_str)
        .collect::<BTreeSet<_>>();
    for lane in &lanes {
        let component_names = strings(lane, "components")
            .iter()
            .map(|binding| {
                binding
                    .rsplit_once('@')
                    .expect("validated component binding")
                    .0
            })
            .collect::<BTreeSet<_>>();
        for route in strings(lane, "routes") {
            let (document, binding) = route.split_once("=>").expect("validated route");
            if !documents.contains(document) {
                return Err(error(
                    source,
                    lane.source_location,
                    format!(
                        "lane `{}` routes undeclared document type `{document}`",
                        lane.id
                    ),
                ));
            }
            let component = binding
                .rsplit_once('@')
                .expect("validated component binding")
                .0;
            if !component_names.contains(component) {
                return Err(error(
                    source,
                    lane.source_location,
                    format!(
                        "lane `{}` routes to a component outside its allowlist",
                        lane.id
                    ),
                ));
            }
        }
    }

    let mut produced = strings(subsystem, "external_inputs")
        .iter()
        .cloned()
        .collect::<BTreeSet<_>>();
    let mut consumed = BTreeSet::new();
    for lane in &lanes {
        produced.extend(strings(lane, "emits").iter().cloned());
        consumed.extend(strings(lane, "accepts").iter().cloned());
    }
    for authority in &authorities {
        produced.extend(strings(authority, "emits").iter().cloned());
        consumed.extend(strings(authority, "accepts").iter().cloned());
    }
    for projector in &projectors {
        consumed.extend(strings(projector, "accepts").iter().cloned());
    }
    if let Some(contract) = consumed.difference(&produced).next() {
        return Err(error(
            source,
            subsystem.source_location,
            format!("contract `{contract}` is consumed but never produced or declared external"),
        ));
    }
    let outputs = strings(subsystem, "external_outputs")
        .iter()
        .cloned()
        .collect::<BTreeSet<_>>();
    let inputs = strings(subsystem, "external_inputs");
    if let Some(contract) = produced
        .difference(&consumed)
        .find(|contract| !outputs.contains(*contract) && !inputs.contains(*contract))
    {
        return Err(error(
            source,
            subsystem.source_location,
            format!("contract `{contract}` is produced but has no consumer or external output"),
        ));
    }
    let mut owners = BTreeSet::new();
    for node in authorities.iter().chain(projectors.iter()) {
        let resource = node.text("owns").expect("validated owns field");
        if !owners.insert(resource) {
            return Err(error(
                source,
                subsystem.source_location,
                format!(
                    "resource `{resource}` has multiple writers; conflict at `{}`",
                    node.id
                ),
            ));
        }
    }
    Ok(())
}

fn defaults(kind: Kind, id: &str, fields: &mut BTreeMap<String, FieldValue>) {
    let text = |fields: &mut BTreeMap<_, _>, name: &str, value: &str| {
        fields
            .entry(name.into())
            .or_insert_with(|| FieldValue::Text(value.into()));
    };
    let number = |fields: &mut BTreeMap<_, _>, name: &str, value| {
        fields
            .entry(name.into())
            .or_insert(FieldValue::Number(value));
    };
    let boolean = |fields: &mut BTreeMap<_, _>, name: &str, value| {
        fields
            .entry(name.into())
            .or_insert(FieldValue::Boolean(value));
    };
    match kind {
        Kind::Source => text(fields, "catalog_key", id),
        Kind::Extract => {
            for name in [
                "require_document",
                "require_location",
                "preserve_coordinates",
            ] {
                boolean(fields, name, true);
            }
        }
        Kind::Query => number(fields, "limit", 100),
        Kind::Lane => {
            number(fields, "minimum_replicas", 1);
            let minimum = match fields.get("minimum_replicas") {
                Some(FieldValue::Number(value)) => *value,
                _ => 1,
            };
            number(fields, "maximum_replicas", minimum);
            number(fields, "concurrency", 1);
        }
        Kind::Authority | Kind::Projector => number(fields, "partitions", 1),
        _ => {}
    }
}

fn reject_unknown(
    kind: Kind,
    fields: &BTreeMap<String, FieldValue>,
    source: &str,
    location: SourceLocation,
) -> Result<(), CompileError> {
    if let Some(name) = fields
        .keys()
        .find(|name| !allowed(kind).contains(&name.as_str()))
    {
        Err(error(
            source,
            location,
            format!("`{}` has no field `{name}`", kind.as_str()),
        ))
    } else {
        Ok(())
    }
}

fn allowed(kind: Kind) -> &'static [&'static str] {
    match kind {
        Kind::Source => &["class", "jurisdiction", "trust", "catalog_key"],
        Kind::Component => &["implements", "version", "abi", "accepts", "emits"],
        Kind::Flow => &["source", "component", "document_type", "schedule"],
        Kind::Extract => &[
            "accepts",
            "formats",
            "decoder",
            "segmenter",
            "analyzers",
            "emits",
            "require_document",
            "require_location",
            "preserve_coordinates",
        ],
        Kind::Fact => &[
            "from",
            "predicate",
            "subject_type",
            "subject_key",
            "value",
            "unit",
            "value_type",
            "period_start",
            "period_end",
            "instant_at",
            "filed_at",
            "observed_at",
            "accepted_at",
            "supersedes",
            "evidence_document",
            "evidence_location",
            "evidence_fields",
        ],
        Kind::Projection => &["from", "dimensions", "measures"],
        Kind::Query => &["corpus", "predicates", "filters", "order_by", "limit"],
        Kind::Compare => &["left", "right", "match_on", "calculation"],
        Kind::Upload => &["document", "extract"],
        Kind::Assert => &["subject", "predicate", "value", "evidence"],
        Kind::Subsystem => &[
            "version",
            "document_types",
            "fact_requirements",
            "external_inputs",
            "external_outputs",
            "lanes",
            "authorities",
            "projectors",
            "scope",
        ],
        Kind::Lane => &[
            "subsystem",
            "class",
            "engine",
            "components",
            "accepts",
            "emits",
            "minimum_replicas",
            "maximum_replicas",
            "concurrency",
            "ordering",
            "resources",
            "routes",
            "audit_subject",
            "audit_failure",
        ],
        Kind::Authority => &[
            "subsystem",
            "kind",
            "accepts",
            "emits",
            "partition_by",
            "partitions",
            "owns",
            "audit_subject",
            "audit_failure",
        ],
        Kind::Projector => &[
            "subsystem",
            "engine",
            "accepts",
            "owns",
            "partitions",
            "audit_subject",
            "audit_failure",
        ],
    }
}

fn text<'a>(
    fields: &'a BTreeMap<String, FieldValue>,
    name: &str,
    source: &str,
    location: SourceLocation,
) -> Result<&'a str, CompileError> {
    match fields.get(name) {
        Some(FieldValue::Text(value)) if !value.is_empty() => Ok(value),
        Some(_) => Err(error(source, location, format!("`{name}` must be text"))),
        None => Err(error(
            source,
            location,
            format!("missing required field `{name}`"),
        )),
    }
}

fn optional_text<'a>(
    fields: &'a BTreeMap<String, FieldValue>,
    name: &str,
    source: &str,
    location: SourceLocation,
) -> Result<Option<&'a str>, CompileError> {
    match fields.get(name) {
        Some(FieldValue::Text(value)) if !value.is_empty() => Ok(Some(value)),
        Some(_) => Err(error(source, location, format!("`{name}` must be text"))),
        None => Ok(None),
    }
}

fn optional_list<'a>(
    fields: &'a BTreeMap<String, FieldValue>,
    name: &str,
    source: &str,
    location: SourceLocation,
) -> Result<Option<&'a [String]>, CompileError> {
    match fields.get(name) {
        Some(FieldValue::List(value)) => Ok(Some(value)),
        Some(_) => Err(error(source, location, format!("`{name}` must be a list"))),
        None => Ok(None),
    }
}

fn nonempty_list<'a>(
    fields: &'a BTreeMap<String, FieldValue>,
    name: &str,
    source: &str,
    location: SourceLocation,
) -> Result<&'a [String], CompileError> {
    let values = optional_list(fields, name, source, location)?
        .ok_or_else(|| error(source, location, format!("missing required field `{name}`")))?;
    if values.is_empty() {
        Err(error(source, location, format!("`{name}` cannot be empty")))
    } else {
        Ok(values)
    }
}

fn number(
    fields: &BTreeMap<String, FieldValue>,
    name: &str,
    source: &str,
    location: SourceLocation,
) -> Result<u32, CompileError> {
    match fields.get(name) {
        Some(FieldValue::Number(value)) => Ok(*value),
        Some(_) => Err(error(
            source,
            location,
            format!("`{name}` must be an integer"),
        )),
        None => Err(error(
            source,
            location,
            format!("missing required field `{name}`"),
        )),
    }
}

fn positive(
    fields: &BTreeMap<String, FieldValue>,
    name: &str,
    source: &str,
    location: SourceLocation,
) -> Result<u32, CompileError> {
    let value = number(fields, name, source, location)?;
    if value == 0 {
        Err(error(
            source,
            location,
            format!("`{name}` must be positive"),
        ))
    } else {
        Ok(value)
    }
}

fn boolean(
    fields: &BTreeMap<String, FieldValue>,
    name: &str,
    source: &str,
    location: SourceLocation,
) -> Result<bool, CompileError> {
    match fields.get(name) {
        Some(FieldValue::Boolean(value)) => Ok(*value),
        Some(_) => Err(error(
            source,
            location,
            format!("`{name}` must be true or false"),
        )),
        None => Err(error(
            source,
            location,
            format!("missing required field `{name}`"),
        )),
    }
}

fn enum_list(
    fields: &BTreeMap<String, FieldValue>,
    name: &str,
    allowed: &[&str],
    source: &str,
    location: SourceLocation,
) -> Result<(), CompileError> {
    for value in optional_list(fields, name, source, location)?.unwrap_or_default() {
        one_of(value, allowed, name, source, location)?;
    }
    Ok(())
}

fn one_of(
    value: &str,
    allowed: &[&str],
    name: &str,
    source: &str,
    location: SourceLocation,
) -> Result<(), CompileError> {
    if allowed.contains(&value) {
        Ok(())
    } else {
        Err(error(
            source,
            location,
            format!("unsupported `{name}` value `{value}`"),
        ))
    }
}

fn predicate(
    value: &str,
    name: &str,
    source: &str,
    location: SourceLocation,
) -> Result<(), CompileError> {
    let (id, revision) = value.rsplit_once('@').ok_or_else(|| {
        error(
            source,
            location,
            format!("{name} requires an explicit `@revision`"),
        )
    })?;
    nonempty(id, name, source, location)?;
    positive_text_number(revision, "predicate revision", source, location)
}

fn component_binding(
    value: &str,
    source: &str,
    location: SourceLocation,
) -> Result<(), CompileError> {
    let (component, version) = value.rsplit_once('@').ok_or_else(|| {
        error(
            source,
            location,
            "pipeline components require an explicit `@version`",
        )
    })?;
    nonempty(component, "component", source, location)?;
    nonempty(version, "component version", source, location)
}

fn ordering(value: &str, source: &str, location: SourceLocation) -> Result<(), CompileError> {
    if value == "unordered" {
        return Ok(());
    }
    let (key, partitions) = split(
        value,
        ':',
        "ordering uses `unordered` or `partition_key:partitions`",
        source,
        location,
    )?;
    one_of(key, PARTITION_KEYS, "ordering key", source, location)?;
    positive_text_number(partitions, "ordering partitions", source, location)
}

fn positive_text_number(
    value: &str,
    name: &str,
    source: &str,
    location: SourceLocation,
) -> Result<(), CompileError> {
    match value.parse::<u32>() {
        Ok(value) if value > 0 => Ok(()),
        _ => Err(error(
            source,
            location,
            format!("{name} must be a positive integer"),
        )),
    }
}

fn split<'a>(
    value: &'a str,
    separator: char,
    message: &str,
    source: &str,
    location: SourceLocation,
) -> Result<(&'a str, &'a str), CompileError> {
    value
        .split_once(separator)
        .ok_or_else(|| error(source, location, message))
}

fn nonempty(
    value: &str,
    name: &str,
    source: &str,
    location: SourceLocation,
) -> Result<(), CompileError> {
    if value.trim().is_empty() {
        Err(error(source, location, format!("{name} cannot be empty")))
    } else {
        Ok(())
    }
}

fn ids_of(declarations: &[ManifestDeclaration], kind: Kind) -> BTreeSet<&str> {
    declarations
        .iter()
        .filter(|declaration| declaration.kind == kind)
        .map(|declaration| declaration.id.as_str())
        .collect()
}

fn nodes_for<'a>(
    declarations: &'a [ManifestDeclaration],
    kind: Kind,
    subsystem: &str,
) -> Vec<&'a ManifestDeclaration> {
    declarations
        .iter()
        .filter(|declaration| {
            declaration.kind == kind && declaration.text("subsystem") == Some(subsystem)
        })
        .collect()
}

fn membership(
    subsystem: &ManifestDeclaration,
    field: &str,
    actual: &[&ManifestDeclaration],
    label: &str,
    source: &str,
) -> Result<(), CompileError> {
    let expected = strings(subsystem, field)
        .iter()
        .map(String::as_str)
        .collect::<BTreeSet<_>>();
    let actual = actual
        .iter()
        .map(|node| node.id.as_str())
        .collect::<BTreeSet<_>>();
    if expected == actual {
        Ok(())
    } else {
        Err(error(
            source,
            subsystem.source_location,
            format!(
                "subsystem {label} membership does not match declarations: expected {expected:?}, found {actual:?}"
            ),
        ))
    }
}

fn strings<'a>(declaration: &'a ManifestDeclaration, field: &str) -> &'a [String] {
    declaration.list(field).unwrap_or_default()
}

fn error(source: &str, location: SourceLocation, message: impl Into<String>) -> CompileError {
    CompileError::new(message, source, location.offset)
}

const EVIDENCE_CLASSES: &[&str] = &[
    "regulatory",
    "government",
    "court",
    "company",
    "journalism",
    "industry",
    "research",
    "web_archive",
];
const TRUST_CLASSES: &[&str] = &[
    "authoritative",
    "first_party",
    "independent",
    "assertion",
    "signal",
];
const DOCUMENT_FORMATS: &[&str] = &[
    "html", "pdf", "text", "csv", "tsv", "json", "xml", "xbrl", "xlsx", "parquet",
];
const VALUE_TYPES: &[&str] = &[
    "text",
    "integer",
    "decimal",
    "boolean",
    "date",
    "timestamp",
    "entity",
    "money",
];
const AGGREGATIONS: &[&str] = &["count", "sum", "min", "max", "average", "any_last"];
const PARTITION_KEYS: &[&str] = &[
    "target_id",
    "document_id",
    "subject_entity_id",
    "root_entity_id",
];
const QUERY_FIELDS: &[&str] = &[
    "subject",
    "predicate",
    "value",
    "unit",
    "period_start",
    "period_end",
    "instant_at",
    "filed_at",
    "observed_at",
    "source",
];
const FILTER_OPERATORS: &[&str] = &[
    "equal",
    "not_equal",
    "greater_than",
    "greater_or_equal",
    "less_than",
    "less_or_equal",
    "contains",
    "in",
];
