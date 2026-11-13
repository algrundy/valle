use crate::{
    error::CompileError,
    manifest::*,
    parser::{ParsedDeclaration, parse},
    validate::validate,
    value::Value,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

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

/// Which declarations a source file is allowed to contain.
///
/// `System` is the composition plane (Virgil-supplied components, worlds).
/// `Client` is the three request planes the design direction calls out —
/// query, search, and fact mutation — grouped under one plane because a
/// single client Valang file (e.g. `client-valang.val`) legitimately mixes
/// all three, and none of them may appear alongside a `system`/`world`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuthorPlane {
    System,
    Client,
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

    pub const fn client(profile: LanguageProfile) -> Self {
        Self {
            profile,
            author_plane: AuthorPlane::Client,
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
    let mut searches = Vec::new();
    let mut fact_mutations = Vec::new();
    for declaration in &parsed.declarations {
        match declaration.kind.as_str() {
            "component" => components.push(lower_component(declaration, source)?),
            "system" => systems.push(lower_picture(declaration, source)?),
            "world" => worlds.push(lower_world(declaration, source)?),
            "query" => queries.push(lower_query(declaration, source)?),
            "search" => searches.push(lower_search(declaration, source)?),
            "facts" => fact_mutations.push(lower_fact_mutation(declaration, source)?),
            other => {
                return err(
                    declaration,
                    source,
                    format!("unknown declaration kind `{other}`"),
                );
            }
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
        &searches,
        &fact_mutations,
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
        searches,
        fact_mutations,
    })
}

// ---------------------------------------------------------------------
// component (schema v3 world-state concept — unchanged since v4; see the doc
// comment on `ValangManifest::components`)
// ---------------------------------------------------------------------

fn lower_component(
    declaration: &ParsedDeclaration,
    source: &str,
) -> Result<ComponentManifest, CompileError> {
    let version = req_text(declaration, "version", source)?.to_owned();
    let schema = req_text(declaration, "schema", source)?.to_owned();
    let storage = match opt_text(declaration, "storage").unwrap_or("durable") {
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
    let configuration = extras(declaration, "component")
        .into_iter()
        .map(|(key, value)| (key, value.render()))
        .collect();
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

// ---------------------------------------------------------------------
// system
// ---------------------------------------------------------------------

fn lower_picture(
    declaration: &ParsedDeclaration,
    source: &str,
) -> Result<SystemManifest, CompileError> {
    let version = req_text(declaration, "version", source)?.to_owned();
    let uses = blueprint_ref(req(declaration, "uses", source)?, declaration, source)?;
    let runtime_lane = opt_text(declaration, "lane")
        .unwrap_or("system")
        .parse::<RuntimeLane>()
        .map_err(|error| {
            CompileError::new(error.to_string(), source, declaration.location.offset)
        })?;
    let role = opt_text(declaration, "role").map(str::to_owned);
    let on = ident_list(opt(declaration, "on"), declaration, source)?;

    let match_object = opt_object(declaration, "match");
    let r#match = ComponentQueryManifest {
        all: ident_list_from_object(&match_object, "all", declaration, source)?,
        any: ident_list_from_object(&match_object, "any", declaration, source)?,
        none: ident_list_from_object(&match_object, "none", declaration, source)?,
        changed: ident_list_from_object(&match_object, "changed", declaration, source)?,
    };

    let reads = blueprint_ref_list(opt(declaration, "reads"), declaration, source)?;
    let writes = blueprint_ref_list(opt(declaration, "writes"), declaration, source)?;
    let run_on = opt_text(declaration, "run-on")
        .unwrap_or(&declaration.name)
        .to_owned();

    let bind = object_entries(opt(declaration, "bind"), declaration, source)?
        .into_iter()
        .map(|(key, value)| Ok((key, blueprint_ref(&value, declaration, source)?)))
        .collect::<Result<BTreeMap<_, _>, CompileError>>()?;

    let with = object_entries(opt(declaration, "with"), declaration, source)?
        .into_iter()
        .map(|(key, value)| (key, to_config(&value)))
        .collect();
    let rules = object_entries(opt(declaration, "rules"), declaration, source)?
        .into_iter()
        .map(|(key, value)| (key, to_config(&value)))
        .collect();

    let runtime = lower_runtime(declaration, runtime_lane, source)?;

    let encoded = serde_json::to_vec(&(
        &declaration.name,
        &version,
        &uses,
        runtime_lane,
        &role,
        &on,
        &r#match,
        &reads,
        &writes,
        &run_on,
        &bind,
        &with,
        &rules,
        &runtime,
    ))
    .unwrap();
    Ok(SystemManifest {
        id: declaration.name.clone(),
        version,
        uses,
        runtime_lane,
        role,
        on,
        r#match,
        reads,
        writes,
        run_on,
        bind,
        with,
        rules,
        runtime,
        digest: digest(&encoded),
        source_location: declaration.location,
    })
}

/// Lowers the `runtime` block (`concurrency`, `replicas: { baseline,
/// elasticity: { down, up }, zero: { allowed, after-idle } }`) into a typed
/// `RuntimePolicy`, validated immediately so invalid ranges fail at compile
/// time rather than surfacing later at planning or actuation time.
fn lower_runtime(
    declaration: &ParsedDeclaration,
    runtime_lane: RuntimeLane,
    source: &str,
) -> Result<RuntimePolicy, CompileError> {
    let Some(runtime_value) = opt(declaration, "runtime") else {
        let policy = RuntimePolicy::default();
        policy.validate(runtime_lane).map_err(|error| {
            CompileError::new(error.to_string(), source, declaration.location.offset)
        })?;
        return Ok(policy);
    };
    let runtime_obj = runtime_value.as_object().ok_or_else(|| {
        CompileError::new(
            format!(
                "`runtime` must be an object, found {}",
                runtime_value.kind_name()
            ),
            source,
            declaration.location.offset,
        )
    })?;
    reject_unknown_object_fields(
        runtime_obj,
        &["concurrency", "replicas"],
        "runtime",
        declaration,
        source,
    )?;

    let concurrency = opt_object_u32(runtime_obj, "concurrency", declaration, source)?.unwrap_or(1);

    let replicas_obj = opt_nested_object(
        runtime_obj,
        "replicas",
        "runtime.replicas",
        declaration,
        source,
    )?;
    if let Some(replicas_obj) = replicas_obj {
        reject_unknown_object_fields(
            replicas_obj,
            &["baseline", "elasticity", "zero"],
            "runtime.replicas",
            declaration,
            source,
        )?;
    }
    let baseline = replicas_obj
        .and_then(|object| opt_object_u32(object, "baseline", declaration, source).transpose())
        .transpose()?
        .unwrap_or(1);

    let elasticity_obj = replicas_obj
        .map(|object| {
            opt_nested_object(
                object,
                "elasticity",
                "runtime.replicas.elasticity",
                declaration,
                source,
            )
        })
        .transpose()?
        .flatten();
    if let Some(elasticity_obj) = elasticity_obj {
        reject_unknown_object_fields(
            elasticity_obj,
            &["down", "up"],
            "runtime.replicas.elasticity",
            declaration,
            source,
        )?;
    }
    let down = elasticity_obj
        .and_then(|object| opt_object_u32(object, "down", declaration, source).transpose())
        .transpose()?
        .unwrap_or(0);
    let up = elasticity_obj
        .and_then(|object| opt_object_u32(object, "up", declaration, source).transpose())
        .transpose()?
        .unwrap_or(0);

    let zero_obj = replicas_obj
        .map(|object| {
            opt_nested_object(object, "zero", "runtime.replicas.zero", declaration, source)
        })
        .transpose()?
        .flatten();
    if let Some(zero_obj) = zero_obj {
        reject_unknown_object_fields(
            zero_obj,
            &["allowed", "after-idle"],
            "runtime.replicas.zero",
            declaration,
            source,
        )?;
    }
    let allowed = zero_obj
        .and_then(|object| opt_object_bool(object, "allowed", declaration, source).transpose())
        .transpose()?
        .unwrap_or(false);
    let after_idle_ms = zero_obj
        .and_then(|object| {
            opt_object_duration_ms(object, "after-idle", declaration, source).transpose()
        })
        .transpose()?;

    let policy = RuntimePolicy {
        concurrency,
        replicas: ReplicaPolicy {
            baseline,
            elasticity: ReplicaElasticity { down, up },
            zero: ScaleToZeroPolicy {
                allowed,
                after_idle_ms,
            },
        },
    };
    policy.validate(runtime_lane).map_err(|error| {
        CompileError::new(error.to_string(), source, declaration.location.offset)
    })?;
    Ok(policy)
}

fn opt_nested_object<'a>(
    object: &'a BTreeMap<String, Value>,
    key: &str,
    path: &str,
    declaration: &ParsedDeclaration,
    source: &str,
) -> Result<Option<&'a BTreeMap<String, Value>>, CompileError> {
    let Some(value) = object.get(key) else {
        return Ok(None);
    };
    value.as_object().map(Some).ok_or_else(|| {
        CompileError::new(
            format!("`{path}` must be an object, found {}", value.kind_name()),
            source,
            declaration.location.offset,
        )
    })
}

fn reject_unknown_object_fields(
    object: &BTreeMap<String, Value>,
    allowed: &[&str],
    path: &str,
    declaration: &ParsedDeclaration,
    source: &str,
) -> Result<(), CompileError> {
    if let Some(key) = object.keys().find(|key| !allowed.contains(&key.as_str())) {
        return err(declaration, source, format!("unknown field `{path}.{key}`"));
    }
    Ok(())
}

/// Reads a `u32` field out of a nested object (`runtime`, `runtime.replicas`,
/// `runtime.replicas.elasticity`, ...). Missing is `Ok(None)`; present but
/// not a non-negative integer is an error.
fn opt_object_u32(
    object: &BTreeMap<String, Value>,
    key: &str,
    declaration: &ParsedDeclaration,
    source: &str,
) -> Result<Option<u32>, CompileError> {
    let Some(value) = object.get(key) else {
        return Ok(None);
    };
    let number = value.as_int().ok_or_else(|| {
        CompileError::new(
            format!("`{key}` must be a number, found {}", value.kind_name()),
            source,
            declaration.location.offset,
        )
    })?;
    u32::try_from(number).map(Some).map_err(|_| {
        CompileError::new(
            format!("`{key}` must be a non-negative integer"),
            source,
            declaration.location.offset,
        )
    })
}

/// Reads a `bool` field out of a nested object. Missing is `Ok(None)`;
/// present but not a boolean is an error.
fn opt_object_bool(
    object: &BTreeMap<String, Value>,
    key: &str,
    declaration: &ParsedDeclaration,
    source: &str,
) -> Result<Option<bool>, CompileError> {
    let Some(value) = object.get(key) else {
        return Ok(None);
    };
    value.as_bool().map(Some).ok_or_else(|| {
        CompileError::new(
            format!("`{key}` must be a boolean, found {}", value.kind_name()),
            source,
            declaration.location.offset,
        )
    })
}

/// Reads a duration literal (`10m`, `30s`, `500ms`, `1h`) out of a nested
/// object, returning milliseconds. Missing is `Ok(None)`; present but not a
/// recognized duration is an error.
fn opt_object_duration_ms(
    object: &BTreeMap<String, Value>,
    key: &str,
    declaration: &ParsedDeclaration,
    source: &str,
) -> Result<Option<u64>, CompileError> {
    let Some(value) = object.get(key) else {
        return Ok(None);
    };
    let text = value.as_text().ok_or_else(|| {
        CompileError::new(
            format!(
                "`{key}` must be a duration like `10m`, found {}",
                value.kind_name()
            ),
            source,
            declaration.location.offset,
        )
    })?;
    parse_duration_ms(text)
        .map(Some)
        .map_err(|error| CompileError::new(error, source, declaration.location.offset))
}

/// Parses a bare duration literal: a non-negative integer immediately
/// followed by a unit suffix (`ms`, `s`, `m`, `h`). No existing Valang value
/// kind carries durations, so this is the one place that vocabulary lives.
fn parse_duration_ms(text: &str) -> Result<u64, String> {
    let text = text.trim();
    let split_at = text
        .find(|c: char| !c.is_ascii_digit())
        .ok_or_else(|| format!("duration `{text}` is missing a unit (ms/s/m/h)"))?;
    let (number, unit) = text.split_at(split_at);
    let number: u64 = number
        .parse()
        .map_err(|_| format!("invalid duration `{text}`"))?;
    let multiplier: u64 = match unit {
        "ms" => 1,
        "s" => 1_000,
        "m" => 60_000,
        "h" => 3_600_000,
        other => {
            return Err(format!(
                "unsupported duration unit `{other}` in `{text}`; use ms/s/m/h"
            ));
        }
    };
    number
        .checked_mul(multiplier)
        .ok_or_else(|| format!("duration `{text}` overflows"))
}

// ---------------------------------------------------------------------
// world
// ---------------------------------------------------------------------

fn lower_world(
    declaration: &ParsedDeclaration,
    source: &str,
) -> Result<WorldManifest, CompileError> {
    let version = req_text(declaration, "version", source)?.to_owned();
    let scope = match opt_text(declaration, "scope").unwrap_or("tenant") {
        "public" => Scope::Public,
        "tenant" => Scope::Tenant,
        "public-or-tenant" | "public_or_tenant" => Scope::PublicOrTenant,
        value => return err(declaration, source, format!("unsupported scope `{value}`")),
    };
    let facts = blueprint_ref_list(opt(declaration, "facts"), declaration, source)?;
    let systems = blueprint_ref_list(opt(declaration, "systems"), declaration, source)?
        .into_iter()
        .map(|reference| {
            let version = reference.version.ok_or_else(|| {
                CompileError::new(
                    "world system bindings require `name@version`",
                    source,
                    declaration.location.offset,
                )
            })?;
            Ok(SystemBinding {
                system: reference.name,
                version,
            })
        })
        .collect::<Result<Vec<_>, CompileError>>()?;
    let routes = route_list(opt(declaration, "routes"), declaration, source)?;
    let page_index = page_index_list(opt(declaration, "page-index"), declaration, source)?;
    let configuration = extras(declaration, "world")
        .into_iter()
        .map(|(key, value)| (key, to_config(&value)))
        .collect();
    // A world without routes keeps the exact digest input it had before
    // routes existed, so adding the field re-digests nothing. The same holds
    // for `page-index`.
    let encoded = if !page_index.is_empty() {
        serde_json::to_vec(&(
            &declaration.name,
            &version,
            &systems,
            &facts,
            scope,
            &configuration,
            &routes,
            &page_index,
        ))
    } else if routes.is_empty() {
        serde_json::to_vec(&(
            &declaration.name,
            &version,
            &systems,
            &facts,
            scope,
            &configuration,
        ))
    } else {
        serde_json::to_vec(&(
            &declaration.name,
            &version,
            &systems,
            &facts,
            scope,
            &configuration,
            &routes,
        ))
    }
    .unwrap();
    Ok(WorldManifest {
        id: declaration.name.clone(),
        version,
        systems,
        facts,
        scope,
        routes,
        page_index,
        configuration,
        digest: digest(&encoded),
        source_location: declaration.location,
    })
}

/// Lowers `page-index: [{from: <system>, contract: document-text-v1}]`.
///
/// Whether `from` is bound and writes the contract is Valled's check, as for
/// routes. This pass fixes the shape and the one indexable contract.
fn page_index_list(
    value: Option<&Value>,
    declaration: &ParsedDeclaration,
    source: &str,
) -> Result<Vec<PageIndexManifest>, CompileError> {
    let entries = match value {
        None => return Ok(Vec::new()),
        Some(Value::List(entries)) => entries,
        Some(other) => {
            return err(
                declaration,
                source,
                format!("`page-index` must be a list, found {}", other.kind_name()),
            );
        }
    };
    let mut seen = BTreeSet::new();
    let mut pins = Vec::new();
    for entry in entries {
        let Some(fields) = entry.as_object() else {
            return err(
                declaration,
                source,
                "each page-index entry must be an object".into(),
            );
        };
        if let Some(key) = fields
            .keys()
            .find(|key| !["from", "contract"].contains(&key.as_str()))
        {
            return err(
                declaration,
                source,
                format!("unknown page-index field `{key}`; expected `from` and `contract`"),
            );
        }
        let text = |key: &str| {
            fields
                .get(key)
                .and_then(Value::as_text)
                .map(str::to_owned)
                .ok_or_else(|| {
                    CompileError::new(
                        format!("page-index requires text field `{key}`"),
                        source,
                        declaration.location.offset,
                    )
                })
        };
        let pin = PageIndexManifest {
            from: text("from")?,
            contract: text("contract")?,
        };
        if pin.contract != PAGE_INDEX_CONTRACT {
            return err(
                declaration,
                source,
                format!(
                    "page-index cannot select `{}`; only `{PAGE_INDEX_CONTRACT}` outputs can be indexed",
                    pin.contract
                ),
            );
        }
        if !seen.insert((pin.from.clone(), pin.contract.clone())) {
            return err(
                declaration,
                source,
                format!(
                    "page-index selects `{}` from `{}` twice",
                    pin.contract, pin.from
                ),
            );
        }
        pins.push(pin);
    }
    Ok(pins)
}

/// Lowers `routes: [{id: ..., from: ..., to: ..., contract: ..., delivery: ...}]`.
///
/// Endpoint existence, contract agreement, and cycle admissibility are
/// Valled's job — it is the only party that knows which systems a deployment
/// actually binds to runners. This pass only fixes the shape.
fn route_list(
    value: Option<&Value>,
    declaration: &ParsedDeclaration,
    source: &str,
) -> Result<Vec<RouteManifest>, CompileError> {
    let entries = match value {
        None => return Ok(Vec::new()),
        Some(Value::List(entries)) => entries,
        Some(other) => {
            return err(
                declaration,
                source,
                format!("`routes` must be a list, found {}", other.kind_name()),
            );
        }
    };
    entries
        .iter()
        .map(|entry| route(entry, declaration, source))
        .collect()
}

fn route(
    value: &Value,
    declaration: &ParsedDeclaration,
    source: &str,
) -> Result<RouteManifest, CompileError> {
    const KNOWN: [&str; 6] = ["id", "from", "to", "contract", "delivery", "transform"];

    let Some(fields) = value.as_object() else {
        return err(
            declaration,
            source,
            format!("each route must be an object, found {}", value.kind_name()),
        );
    };
    for key in fields.keys() {
        if KNOWN.contains(&key.as_str()) {
            continue;
        }
        // Called out by name: a route's transport is derived from the
        // deployment, so an authored subject would be silently ignored.
        let message = if key == "subject" {
            "a route cannot declare `subject`; Valled derives the target              subject from the deployment and the target runner"
                .to_owned()
        } else {
            format!("unknown route field `{key}`; expected one of {KNOWN:?}")
        };
        return err(declaration, source, message);
    }

    let text = |key: &str| -> Result<String, CompileError> {
        fields
            .get(key)
            .ok_or_else(|| {
                CompileError::new(
                    format!("route requires field `{key}`"),
                    source,
                    declaration.location.offset,
                )
            })?
            .as_text()
            .map(str::to_owned)
            .ok_or_else(|| {
                CompileError::new(
                    format!("route field `{key}` must be text"),
                    source,
                    declaration.location.offset,
                )
            })
    };

    let id = text("id")?;
    let from = text("from")?;
    let to = text("to")?;
    let contract = blueprint_ref(
        fields.get("contract").ok_or_else(|| {
            CompileError::new(
                "route requires field `contract`",
                source,
                declaration.location.offset,
            )
        })?,
        declaration,
        source,
    )?;
    let delivery = match fields.get("delivery") {
        None => RouteDelivery::Direct,
        Some(value) => match value.as_text() {
            Some("direct") => RouteDelivery::Direct,
            Some("dedupe") => RouteDelivery::Dedupe,
            Some(other) => {
                return err(
                    declaration,
                    source,
                    format!("unsupported route delivery `{other}`; expected `direct` or `dedupe`"),
                );
            }
            None => {
                return err(
                    declaration,
                    source,
                    format!(
                        "route field `delivery` must be text, found {}",
                        value.kind_name()
                    ),
                );
            }
        },
    };
    let transform = match fields.get("transform") {
        None => None,
        Some(_) => Some(text("transform")?),
    };
    Ok(RouteManifest {
        id,
        from,
        to,
        contract,
        delivery,
        transform,
    })
}

// ---------------------------------------------------------------------
// query
// ---------------------------------------------------------------------

fn lower_query(
    declaration: &ParsedDeclaration,
    source: &str,
) -> Result<QueryManifest, CompileError> {
    let world = req_text(declaration, "world", source)?.to_owned();
    let targets = blueprint_ref_list(opt(declaration, "all"), declaration, source)?;
    let predicates = ident_list(opt(declaration, "where"), declaration, source)?
        .into_iter()
        .map(|value| parse_predicate(declaration, source, &value))
        .collect::<Result<Vec<_>, _>>()?;
    let order_by = ident_list(opt(declaration, "order-by"), declaration, source)?
        .into_iter()
        .map(|value| parse_order(declaration, source, &value))
        .collect::<Result<Vec<_>, _>>()?;
    let select = ident_list(opt(declaration, "select"), declaration, source)?;
    let limit = limit_field(declaration, source)?;
    let encoded = serde_json::to_vec(&(
        &declaration.name,
        &world,
        &targets,
        &predicates,
        &select,
        &order_by,
        limit,
    ))
    .unwrap();
    Ok(QueryManifest {
        id: declaration.name.clone(),
        world,
        targets,
        predicates,
        select,
        order_by,
        limit,
        digest: digest(&encoded),
        source_location: declaration.location,
    })
}

// ---------------------------------------------------------------------
// search
// ---------------------------------------------------------------------

fn lower_search(
    declaration: &ParsedDeclaration,
    source: &str,
) -> Result<SearchManifest, CompileError> {
    let world = req_text(declaration, "world", source)?.to_owned();
    let index = req_text(declaration, "index", source)?.to_owned();
    let text = req_text(declaration, "text", source)?.to_owned();
    let filters = ident_list(opt(declaration, "filters"), declaration, source)?
        .into_iter()
        .map(|value| parse_predicate(declaration, source, &value))
        .collect::<Result<Vec<_>, _>>()?;
    let select = ident_list(opt(declaration, "select"), declaration, source)?;
    let limit = limit_field(declaration, source)?;
    let encoded = serde_json::to_vec(&(
        &declaration.name,
        &world,
        &index,
        &text,
        &filters,
        &select,
        limit,
    ))
    .unwrap();
    Ok(SearchManifest {
        id: declaration.name.clone(),
        world,
        index,
        text,
        filters,
        select,
        limit,
        digest: digest(&encoded),
        source_location: declaration.location,
    })
}

// ---------------------------------------------------------------------
// facts (mutation commands: assert / supersede / retract)
// ---------------------------------------------------------------------

fn lower_fact_mutation(
    declaration: &ParsedDeclaration,
    source: &str,
) -> Result<FactMutationManifest, CompileError> {
    let world = req_text(declaration, "world", source)?.to_owned();

    let mut actions = ["assert", "supersede", "retract"]
        .into_iter()
        .filter_map(|keyword| opt(declaration, keyword).map(|value| (keyword, value)));
    let (keyword, target_value) = actions.next().ok_or_else(|| {
        CompileError::new(
            "`facts` requires one of `assert`, `supersede`, or `retract`",
            source,
            declaration.location.offset,
        )
    })?;
    if actions.next().is_some() {
        return err(
            declaration,
            source,
            "`facts` may only specify one of `assert`, `supersede`, or `retract`".into(),
        );
    }
    let action = match keyword {
        "assert" => FactAction::Assert,
        "supersede" => FactAction::Supersede,
        "retract" => FactAction::Retract,
        _ => unreachable!(),
    };
    let fact = blueprint_ref(target_value, declaration, source)?;

    let identity = object_entries(opt(declaration, "identity"), declaration, source)?
        .into_iter()
        .map(|(key, value)| (key, to_config(&value)))
        .collect();
    let values = object_entries(opt(declaration, "values"), declaration, source)?
        .into_iter()
        .map(|(key, value)| (key, to_config(&value)))
        .collect();
    let evidence = opt_text(declaration, "evidence").map(str::to_owned);
    let reason = opt_text(declaration, "reason").map(str::to_owned);

    if matches!(action, FactAction::Assert | FactAction::Supersede) {
        let values_object = opt_object(declaration, "values");
        if values_object
            .as_ref()
            .is_none_or(|object| object.is_empty())
        {
            return err(
                declaration,
                source,
                format!(
                    "`{}` requires a non-empty `values` object",
                    action.keyword()
                ),
            );
        }
    }
    if evidence.is_none() {
        return err(
            declaration,
            source,
            "fact mutations require `evidence`".into(),
        );
    }

    let encoded = serde_json::to_vec(&(
        &declaration.name,
        &world,
        action,
        &fact,
        &identity,
        &values,
        &evidence,
        &reason,
    ))
    .unwrap();
    Ok(FactMutationManifest {
        id: declaration.name.clone(),
        world,
        action,
        fact,
        identity,
        values,
        evidence,
        reason,
        digest: digest(&encoded),
        source_location: declaration.location,
    })
}

fn limit_field(declaration: &ParsedDeclaration, source: &str) -> Result<u32, CompileError> {
    match opt(declaration, "limit") {
        None => Ok(100),
        Some(Value::Int(value)) => u32::try_from(*value).map_err(|_| {
            CompileError::new(
                "limit must be a non-negative integer",
                source,
                declaration.location.offset,
            )
        }),
        Some(other) => err(
            declaration,
            source,
            format!("limit must be an integer, found {}", other.kind_name()),
        ),
    }
}

/// Parses one `component.field|operator|value` (or bare `field|operator|value`,
/// as used by search `filters` that don't name a component) predicate token.
///
/// This is exactly two `|` separators, not three: the earlier draft of this
/// function split on `|` first and only then tried to recover `component`
/// and `field` as independently-split parts, which is wrong for the actual
/// wire format — `component` and `field` share a single pipe-delimited slot,
/// joined by `.`, not by `|`. Splitting on `|` first here and peeling
/// `component`/`field` apart with `rsplit_once('.')` afterward is what keeps
/// this consistent with `FrontendQueryContract::to_valang`'s rendering.
fn parse_predicate(
    declaration: &ParsedDeclaration,
    source: &str,
    value: &str,
) -> Result<QueryPredicate, CompileError> {
    let mut parts = value.splitn(3, '|');
    let component_field = parts.next().unwrap_or_default();
    let operator = parts.next().and_then(QueryOperator::parse);
    let operand = parts.next().unwrap_or_default();
    if component_field.is_empty() || operator.is_none() || operand.is_empty() {
        return err(
            declaration,
            source,
            "predicates require `component.field|operator|value` or `field|operator|value`".into(),
        );
    }
    let (component, field) = component_field
        .rsplit_once('.')
        .unwrap_or(("", component_field));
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
            "ordering requires `field|asc` or `field|desc`",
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
                "ordering direction must be `asc` or `desc`".into(),
            );
        }
    };
    Ok(QueryOrder {
        field: field.into(),
        direction,
    })
}

// ---------------------------------------------------------------------
// Value accessors shared by every `lower_*` function above.
// ---------------------------------------------------------------------

fn req<'a>(
    declaration: &'a ParsedDeclaration,
    name: &str,
    source: &str,
) -> Result<&'a Value, CompileError> {
    opt(declaration, name).ok_or_else(|| {
        CompileError::new(
            format!("`{}` requires field `{name}`", declaration.kind),
            source,
            declaration.location.offset,
        )
    })
}

fn opt<'a>(declaration: &'a ParsedDeclaration, name: &str) -> Option<&'a Value> {
    declaration.fields.get(name)
}

fn req_text<'a>(
    declaration: &'a ParsedDeclaration,
    name: &str,
    source: &str,
) -> Result<&'a str, CompileError> {
    let value = req(declaration, name, source)?;
    value.as_text().ok_or_else(|| {
        CompileError::new(
            format!("`{name}` must be text, found {}", value.kind_name()),
            source,
            declaration.location.offset,
        )
    })
}

fn opt_text<'a>(declaration: &'a ParsedDeclaration, name: &str) -> Option<&'a str> {
    opt(declaration, name).and_then(Value::as_text)
}

fn opt_object(declaration: &ParsedDeclaration, name: &str) -> Option<BTreeMap<String, Value>> {
    opt(declaration, name).and_then(Value::as_object).cloned()
}

/// A field whose value must be an object (`bind`, `with`, `rules`,
/// `identity`, `values`) — missing is treated as empty, present-but-wrong-shape
/// is an error.
fn object_entries(
    value: Option<&Value>,
    declaration: &ParsedDeclaration,
    source: &str,
) -> Result<BTreeMap<String, Value>, CompileError> {
    match value {
        None => Ok(BTreeMap::new()),
        Some(Value::Object(entries)) => Ok(entries.clone()),
        Some(other) => err(
            declaration,
            source,
            format!("expected an object, found {}", other.kind_name()),
        ),
    }
}

/// A field whose value must be a list of plain text tokens (`on`, `select`,
/// `where`, `filters`, `order-by`, and `match`'s `all`/`any`/`none`).
fn ident_list(
    value: Option<&Value>,
    declaration: &ParsedDeclaration,
    source: &str,
) -> Result<Vec<String>, CompileError> {
    match value {
        None => Ok(Vec::new()),
        Some(Value::List(items)) => items
            .iter()
            .map(|item| {
                item.as_text().map(str::to_owned).ok_or_else(|| {
                    CompileError::new(
                        format!("list entries must be text, found {}", item.kind_name()),
                        source,
                        declaration.location.offset,
                    )
                })
            })
            .collect(),
        Some(other) => err(
            declaration,
            source,
            format!("expected a list, found {}", other.kind_name()),
        ),
    }
}

fn ident_list_from_object(
    object: &Option<BTreeMap<String, Value>>,
    key: &str,
    declaration: &ParsedDeclaration,
    source: &str,
) -> Result<Vec<String>, CompileError> {
    let Some(object) = object else {
        return Ok(Vec::new());
    };
    ident_list(object.get(key), declaration, source)
}

/// A field whose value is one blueprint/fact/component reference —
/// `tracked-company` (unversioned) or `annual-revenue@1.0.0` (versioned).
fn blueprint_ref(
    value: &Value,
    declaration: &ParsedDeclaration,
    source: &str,
) -> Result<BlueprintRef, CompileError> {
    match value {
        Value::Ident(name) => Ok(BlueprintRef::unversioned(name.clone())),
        Value::VersionedIdent { name, version } => {
            Ok(BlueprintRef::versioned(name.clone(), version.clone()))
        }
        other => err(
            declaration,
            source,
            format!(
                "expected an identifier or `name@version`, found {}",
                other.kind_name()
            ),
        ),
    }
}

/// A field whose value is a list of blueprint/fact references (`reads`,
/// `writes`, `world.facts`, `world.systems`).
fn blueprint_ref_list(
    value: Option<&Value>,
    declaration: &ParsedDeclaration,
    source: &str,
) -> Result<Vec<BlueprintRef>, CompileError> {
    match value {
        None => Ok(Vec::new()),
        Some(Value::List(items)) => items
            .iter()
            .map(|item| blueprint_ref(item, declaration, source))
            .collect(),
        Some(other) => err(
            declaration,
            source,
            format!("expected a list, found {}", other.kind_name()),
        ),
    }
}

/// Converts the parser's internal `Value` into the manifest's stable,
/// JSON-safe `ConfigValue` for freeform maps (`with`, `rules`, fact
/// `identity`/`values`) whose keys this compiler doesn't otherwise know
/// about. `Ident`, `String`, `VersionedIdent`, and `Expression` all
/// collapse to text here — the distinction between them matters to the
/// grammar (it's what decided how to parse the source) but not to a
/// consumer that just wants "the configured value."
fn to_config(value: &Value) -> ConfigValue {
    match value {
        Value::Ident(text) | Value::String(text) | Value::Expression(text) => {
            ConfigValue::Text(text.clone())
        }
        Value::VersionedIdent { name, version } => ConfigValue::Text(format!("{name}@{version}")),
        Value::Int(number) => ConfigValue::Int(*number),
        Value::Float(number) => ConfigValue::Float(*number),
        Value::Bool(flag) => ConfigValue::Bool(*flag),
        Value::List(items) => ConfigValue::List(items.iter().map(to_config).collect()),
        Value::Object(entries) => ConfigValue::Object(
            entries
                .iter()
                .map(|(key, value)| (key.clone(), to_config(value)))
                .collect(),
        ),
    }
}

fn extras(declaration: &ParsedDeclaration, kind: &str) -> BTreeMap<String, Value> {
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
