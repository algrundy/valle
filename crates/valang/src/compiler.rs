use crate::{
    error::CompileError,
    manifest::*,
    parser::{ParsedDeclaration, parse},
    validate::validate,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LanguageProfile {
    Valle,
    Felix,
}

impl LanguageProfile {
    /// Compatibility constant for the original lowercase public API.
    #[allow(non_upper_case_globals)]
    pub const valle: Self = Self::Valle;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuthorPlane {
    System,
    Query,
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

    pub const fn query(profile: LanguageProfile) -> Self {
        Self {
            profile,
            author_plane: AuthorPlane::Query,
        }
    }

    pub const fn workspace(profile: LanguageProfile) -> Self {
        Self {
            profile,
            author_plane: AuthorPlane::Workspace,
        }
    }
}

pub fn compile(source: &str, options: CompileOptions) -> Result<ValangManifest, CompileError> {
    let parsed = parse(source)?;
    validate(&parsed.declarations, source, options.author_plane)?;
    let mut components = Vec::new();
    let mut systems = Vec::new();
    let mut worlds = Vec::new();
    let mut queries = Vec::new();
    for declaration in &parsed.declarations {
        match declaration.kind.as_str() {
            "component" => components.push(lower_component(declaration, source)?),
            "system" => systems.push(lower_system(declaration, source)?),
            "world" => worlds.push(lower_world(declaration, source)?),
            "query" => queries.push(lower_query(declaration, source)?),
            _ => unreachable!(),
        }
    }
    let source_digest = digest(source.as_bytes());
    let unsigned = serde_json::to_vec(&(
        MANIFEST_SCHEMA_VERSION,
        options.profile,
        options.author_plane,
        &source_digest,
        &components,
        &systems,
        &worlds,
        &queries,
    ))
    .map_err(|error| {
        CompileError::new(format!("could not serialize manifest: {error}"), source, 0)
    })?;
    Ok(ValangManifest {
        schema_version: MANIFEST_SCHEMA_VERSION,
        profile: options.profile,
        author_plane: options.author_plane,
        source_digest,
        manifest_digest: digest(&unsigned),
        components,
        systems,
        worlds,
        queries,
    })
}

fn lower_component(
    declaration: &ParsedDeclaration,
    source: &str,
) -> Result<ComponentManifest, CompileError> {
    let version = req(declaration, "version", source)?.to_owned();
    let schema = req(declaration, "schema", source)?.to_owned();
    let storage = match opt(declaration, "storage").unwrap_or("durable") {
        "hot" => ComponentStorage::Hot,
        "durable" => ComponentStorage::Durable,
        "blob-reference" | "blob_reference" => ComponentStorage::BlobReference,
        value => {
            return err(
                declaration,
                source,
                format!("unsupported component storage `{value}`"),
            );
        }
    };
    let configuration = extras(declaration, "component");
    let encoded = serde_json::to_vec(&(
        &declaration.name,
        &version,
        &schema,
        storage,
        &configuration,
    ))
    .unwrap();
    Ok(ComponentManifest {
        id: declaration.name.clone(),
        version,
        schema,
        storage,
        configuration,
        digest: digest(&encoded),
        source_location: declaration.location,
    })
}

fn lower_system(
    declaration: &ParsedDeclaration,
    source: &str,
) -> Result<SystemManifest, CompileError> {
    let version = req(declaration, "version", source)?.to_owned();
    let implementation = req(declaration, "implements", source)?.to_owned();
    let query = component_query(declaration);
    let reads = list(opt(declaration, "reads"));
    let writes = list(opt(declaration, "writes"));
    let runner = opt(declaration, "runner")
        .unwrap_or(&declaration.name)
        .to_owned();
    let configuration = extras(declaration, "system");
    let encoded = serde_json::to_vec(&(
        &declaration.name,
        &version,
        &implementation,
        &query,
        &reads,
        &writes,
        &runner,
        &configuration,
    ))
    .unwrap();
    Ok(SystemManifest {
        id: declaration.name.clone(),
        version,
        implementation,
        abi: opt(declaration, "abi").map(str::to_owned),
        query,
        reads,
        writes,
        runner,
        configuration,
        digest: digest(&encoded),
        source_location: declaration.location,
    })
}

fn lower_world(
    declaration: &ParsedDeclaration,
    source: &str,
) -> Result<WorldManifest, CompileError> {
    let version = req(declaration, "version", source)?.to_owned();
    let scope = match opt(declaration, "scope").unwrap_or("tenant") {
        "public" => Scope::Public,
        "tenant" => Scope::Tenant,
        "public-or-tenant" | "public_or_tenant" => Scope::PublicOrTenant,
        value => return err(declaration, source, format!("unsupported scope `{value}")),
    };
    let systems = list(opt(declaration, "systems"))
        .into_iter()
        .map(|value| {
            let (system, version) = value.rsplit_once('@').ok_or_else(|| {
                CompileError::new(
                    "system bindings require `name@version`",
                    source,
                    declaration.location.offset,
                )
            })?;
            Ok(SystemBinding {
                system: system.into(),
                version: version.into(),
            })
        })
        .collect::<Result<Vec<_>, CompileError>>()?;
    let configuration = extras(declaration, "world");
    let encoded =
        serde_json::to_vec(&(&declaration.name, &version, &systems, scope, &configuration))
            .unwrap();
    Ok(WorldManifest {
        id: declaration.name.clone(),
        version,
        systems,
        scope,
        configuration,
        digest: digest(&encoded),
        source_location: declaration.location,
    })
}

fn lower_query(
    declaration: &ParsedDeclaration,
    source: &str,
) -> Result<QueryManifest, CompileError> {
    let world = req(declaration, "world", source)?.to_owned();
    let components = component_query(declaration);
    let predicates = list(opt(declaration, "where"))
        .into_iter()
        .map(|value| parse_predicate(declaration, source, &value))
        .collect::<Result<Vec<_>, _>>()?;
    let order_by = list(opt(declaration, "order_by"))
        .into_iter()
        .map(|value| parse_order(declaration, source, &value))
        .collect::<Result<Vec<_>, _>>()?;
    let select = list(opt(declaration, "select"));
    let limit = opt(declaration, "limit")
        .unwrap_or("100")
        .parse::<u32>()
        .map_err(|_| {
            CompileError::new(
                "query limit must be an integer",
                source,
                declaration.location.offset,
            )
        })?;
    let encoded = serde_json::to_vec(&(
        &declaration.name,
        &world,
        &components,
        &predicates,
        &select,
        &order_by,
        limit,
    ))
    .unwrap();
    Ok(QueryManifest {
        id: declaration.name.clone(),
        world,
        components,
        predicates,
        select,
        order_by,
        limit,
        digest: digest(&encoded),
        source_location: declaration.location,
    })
}

fn component_query(declaration: &ParsedDeclaration) -> ComponentQueryManifest {
    ComponentQueryManifest {
        all: list(opt(declaration, "all")),
        any: list(opt(declaration, "any")),
        none: list(opt(declaration, "none")),
        changed: list(opt(declaration, "changed")),
    }
}

fn parse_predicate(
    declaration: &ParsedDeclaration,
    source: &str,
    value: &str,
) -> Result<QueryPredicate, CompileError> {
    let mut parts = value.splitn(4, '|');
    let component = parts.next().unwrap_or_default();
    let field = parts.next().unwrap_or_default();
    let operator = parts.next().and_then(QueryOperator::parse);
    let operand = parts.next().unwrap_or_default();
    if component.is_empty() || field.is_empty() || operator.is_none() || operand.is_empty() {
        return err(
            declaration,
            source,
            "query predicates require `component|field|operator|value`".into(),
        );
    }
    Ok(QueryPredicate {
        component: component.into(),
        field: field.into(),
        operator: operator.unwrap(),
        value: operand.into(),
    })
}

fn parse_order(
    declaration: &ParsedDeclaration,
    source: &str,
    value: &str,
) -> Result<QueryOrder, CompileError> {
    let (field, direction) = value.rsplit_once('|').ok_or_else(|| {
        CompileError::new(
            "query ordering requires `field|asc` or `field|desc`",
            source,
            declaration.location.offset,
        )
    })?;
    let direction = match direction {
        "asc" => SortDirection::Ascending,
        "desc" => SortDirection::Descending,
        _ => {
            return err(
                declaration,
                source,
                "query ordering direction must be `asc` or `desc`".into(),
            );
        }
    };
    Ok(QueryOrder {
        field: field.into(),
        direction,
    })
}

fn req<'a>(
    declaration: &'a ParsedDeclaration,
    name: &str,
    source: &str,
) -> Result<&'a str, CompileError> {
    opt(declaration, name).ok_or_else(|| {
        CompileError::new(
            format!("`{}` requires field `{name}`", declaration.kind),
            source,
            declaration.location.offset,
        )
    })
}

fn opt<'a>(declaration: &'a ParsedDeclaration, name: &str) -> Option<&'a str> {
    declaration
        .fields
        .get(name)
        .map(|value| value.trim().trim_matches('"'))
}

pub(crate) fn list(value: Option<&str>) -> Vec<String> {
    value
        .unwrap_or("")
        .trim()
        .trim_start_matches('[')
        .trim_end_matches(']')
        .split(',')
        .map(|entry| entry.trim().trim_matches('"').to_owned())
        .filter(|entry| !entry.is_empty())
        .collect()
}

fn extras(declaration: &ParsedDeclaration, kind: &str) -> BTreeMap<String, String> {
    let known = known_fields(kind);
    declaration
        .fields
        .iter()
        .filter(|(key, _)| !known.contains(key.as_str()))
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect()
}

fn err<T>(
    declaration: &ParsedDeclaration,
    source: &str,
    message: String,
) -> Result<T, CompileError> {
    Err(CompileError::new(
        message,
        source,
        declaration.location.offset,
    ))
}
