use std::collections::{BTreeMap, BTreeSet};

use valang::{ValangManifest, WorldManifest, derive_world_graph};

use crate::{
    catalog,
    catalog::ComponentMap,
    proto::{
        Anchor, Composition, CompositionPlan, Diagnostic, PlanPath, PlanSummary, PlanUnit,
        Severity, Symbol as ProtoSymbol, anchor::Target,
    },
    services::compose::{feedback::feedback_link_ids, proto::Lowering},
};

pub fn now() -> prost_types::Timestamp {
    let elapsed = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    prost_types::Timestamp {
        seconds: elapsed.as_secs() as i64,
        nanos: elapsed.subsec_nanos() as i32,
    }
}

pub fn failed_plan(diagnostics: Vec<Diagnostic>, components: &ComponentMap) -> CompositionPlan {
    CompositionPlan {
        deployable: false,
        diagnostics,
        composition_digest: String::new(),
        catalog_digest: catalog::digest_with_components(components),
        paths: vec![],
        units: vec![],
        summary: Some(PlanSummary::default()),
        world_id: String::new(),
    }
}

pub fn with_diagnostic(
    mut plan: CompositionPlan,
    code: &str,
    message: &str,
    remedy: &str,
) -> CompositionPlan {
    plan.deployable = false;
    plan.diagnostics.push(Diagnostic {
        code: code.into(),
        message: message.into(),
        severity: Severity::Error as i32,
        anchor: None,
        remedy: remedy.into(),
    });
    plan
}

pub fn comma(values: &BTreeSet<String>) -> String {
    values.iter().cloned().collect::<Vec<_>>().join(", ")
}

/// The symbol setting that opts one producer output into page indexing:
/// `page_index: { output: "<output port>" }`. It is deployment authority, not
/// component configuration, so it never reaches the component's `with:`.
pub const PAGE_INDEX_SETTING: &str = "page_index";

/// The contract a symbol opts into page indexing, if any.
///
/// Absent means off, which is every composition saved before the option
/// existed. A present value must be exactly `{output: <port>}` naming one of
/// the release's outputs whose contract is `document-text-v1`.
pub fn page_index_output(
    symbol: &ProtoSymbol,
    outputs: &[catalog::Port],
) -> Result<Option<String>, Diagnostic> {
    use prost_types::value::Kind;

    let Some(value) = symbol
        .settings
        .as_ref()
        .and_then(|settings| settings.fields.get(PAGE_INDEX_SETTING))
    else {
        return Ok(None);
    };
    let invalid = |message: String| Diagnostic {
        code: "invalid_page_index".into(),
        message,
        severity: Severity::Error as i32,
        anchor: Some(crate::services::compose::validation::aux::setting_anchor(
            symbol,
            PAGE_INDEX_SETTING,
        )),
        remedy: format!(
            "Set `{PAGE_INDEX_SETTING}` to {{\"output\": \"{}\"}} on a producer with that output, or remove it.",
            valang::PAGE_INDEX_CONTRACT
        ),
    };
    let output = match &value.kind {
        Some(Kind::StructValue(fields))
            if fields.fields.len() == 1 && fields.fields.contains_key("output") =>
        {
            match &fields.fields["output"].kind {
                Some(Kind::StringValue(output)) if !output.trim().is_empty() => output,
                _ => {
                    return Err(invalid(format!(
                        "“{}” page indexing must name an output port.",
                        symbol.label
                    )));
                }
            }
        }
        _ => {
            return Err(invalid(format!(
                "“{}” page indexing must be an object with exactly one `output`.",
                symbol.label
            )));
        }
    };
    let port = outputs
        .iter()
        .find(|port| &port.name == output)
        .ok_or_else(|| {
            invalid(format!(
                "“{}” has no output `{output}` to index.",
                symbol.label
            ))
        })?;
    if port.contract.as_str() != valang::PAGE_INDEX_CONTRACT {
        return Err(invalid(format!(
            "“{}” output `{output}` carries `{}`; only `{}` can be page-indexed.",
            symbol.label,
            port.contract.as_str(),
            valang::PAGE_INDEX_CONTRACT
        )));
    }
    Ok(Some(port.contract.as_str().to_owned()))
}

/// Settings become `with:` entries, rendered from the exact protobuf values:
/// keys verbatim, objects and lists recursively, integers and decimals as
/// numbers. Nothing is reshaped or skipped. A value Valang cannot carry is an
/// `unsupported_setting_value` diagnostic naming the path inside the setting.
pub fn settings_block(symbol: &ProtoSymbol) -> Result<Vec<String>, Diagnostic> {
    let Some(settings) = &symbol.settings else {
        return Ok(vec![]);
    };
    let mut lines = Vec::new();
    for (key, value) in &settings.fields {
        if key == PAGE_INDEX_SETTING {
            continue;
        }
        let rendered = setting_key(key, "")
            .and_then(|()| render_setting(value, &format!("/{}", pointer_token(key))))
            .map_err(|problem| problem.diagnostic(symbol, key))?;
        lines.push(format!("{key}: {rendered}"));
    }
    Ok(lines)
}

/// Why a setting value cannot be lowered, and where inside it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnsupportedSetting {
    /// JSON Pointer from the symbol's settings root, e.g. `/bindings/lab/gains_db`.
    pub path: String,
    pub reason: String,
}

impl UnsupportedSetting {
    pub fn diagnostic(&self, symbol: &ProtoSymbol, setting: &str) -> Diagnostic {
        Diagnostic {
            code: "unsupported_setting_value".into(),
            message: format!(
                "“{}” has a value at `{}` that cannot be deployed: {}.",
                symbol.label, self.path, self.reason
            ),
            severity: Severity::Error as i32,
            anchor: Some(crate::services::compose::validation::aux::setting_anchor(
                symbol, setting,
            )),
            remedy: "Remove or replace that value; it would otherwise be lost or misread.".into(),
        }
    }
}

/// The largest integer a protobuf `NumberValue` (an `f64`) holds exactly.
const MAXIMUM_EXACT_INTEGER: f64 = 9_007_199_254_740_991.0;

/// Renders one setting value as Valang source.
pub fn render_setting(
    value: &prost_types::Value,
    path: &str,
) -> Result<String, UnsupportedSetting> {
    use prost_types::value::Kind;

    let unsupported = |reason: &str| UnsupportedSetting {
        path: if path.is_empty() {
            "/".into()
        } else {
            path.to_owned()
        },
        reason: reason.to_owned(),
    };
    match &value.kind {
        Some(Kind::StringValue(text)) => Ok(format!("\"{}\"", escape(text))),
        Some(Kind::BoolValue(flag)) => Ok(flag.to_string()),
        Some(Kind::NumberValue(number)) => {
            if !number.is_finite() {
                Err(unsupported("numbers must be finite"))
            } else if number.fract() == 0.0 {
                // Integral doubles are integers; beyond 2^53 the client could
                // not have sent the integer it meant.
                if number.abs() > MAXIMUM_EXACT_INTEGER {
                    Err(unsupported(
                        "integers larger than 2^53 - 1 cannot be represented exactly",
                    ))
                } else {
                    Ok(format!("{}", *number as i64))
                }
            } else {
                let finite = valang::FiniteF64::new(*number)
                    .ok_or_else(|| unsupported("numbers must be finite"))?;
                Ok(finite.to_source())
            }
        }
        Some(Kind::ListValue(list)) => {
            let items = list
                .values
                .iter()
                .enumerate()
                .map(|(index, item)| render_setting(item, &format!("{path}/{index}")))
                .collect::<Result<Vec<_>, _>>()?;
            Ok(format!("[{}]", items.join(", ")))
        }
        Some(Kind::StructValue(object)) => {
            let entries = object
                .fields
                .iter()
                .map(|(key, item)| {
                    setting_key(key, path)?;
                    let rendered = render_setting(item, &format!("{path}/{}", pointer_token(key)))?;
                    Ok(format!("{key}: {rendered}"))
                })
                .collect::<Result<Vec<_>, UnsupportedSetting>>()?;
            Ok(if entries.is_empty() {
                "{}".into()
            } else {
                format!("{{ {} }}", entries.join(", "))
            })
        }
        Some(Kind::NullValue(_)) | None => Err(unsupported("null has no deployable meaning")),
    }
}

/// Keys are emitted verbatim, so they must already be Valang identifiers
/// (`[A-Za-z0-9_.-]+`). `fft_size` stays `fft_size`; a key outside that
/// grammar is an error rather than a silently renamed setting.
fn setting_key(key: &str, path: &str) -> Result<(), UnsupportedSetting> {
    if !key.is_empty()
        && key
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.'))
    {
        return Ok(());
    }
    Err(UnsupportedSetting {
        path: format!("{path}/{}", pointer_token(key)),
        reason: "keys may contain only letters, digits, `_`, `-` and `.`".into(),
    })
}

fn pointer_token(key: &str) -> String {
    key.replace('~', "~0").replace('/', "~1")
}

pub fn escape(text: &str) -> String {
    text.replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', "\\n")
        .replace('\t', "\\t")
}

/// A stable, language-safe identifier from a display label. Falls back to the
/// symbol's own id so an emoji-only name still lowers rather than failing.
pub fn slug(value: &str, fallback: &str) -> String {
    let mut out = String::new();
    let mut last_dash = false;
    for character in value.chars() {
        if character.is_ascii_alphanumeric() {
            out.push(character.to_ascii_lowercase());
            last_dash = false;
        } else if !last_dash && !out.is_empty() {
            out.push('-');
            last_dash = true;
        }
    }
    let trimmed = out.trim_matches('-').to_owned();
    if trimmed.is_empty() {
        slug_fallback(fallback)
    } else {
        trimmed
    }
}

pub fn slug_fallback(fallback: &str) -> String {
    let cleaned: String = fallback
        .chars()
        .filter(|character| character.is_ascii_alphanumeric() || *character == '-')
        .collect();
    if cleaned.is_empty() {
        "symbol".into()
    } else {
        cleaned.to_ascii_lowercase()
    }
}

// ---------------------------------------------------------------------------
// Plan shape
// ---------------------------------------------------------------------------

pub fn summarize(
    manifest: &ValangManifest,
    world: &WorldManifest,
    composition: &Composition,
    _lowering: &Lowering,
    components: &ComponentMap,
) -> PlanSummary {
    let blueprint_count = derive_world_graph(manifest, world)
        .map(|graph| {
            graph
                .nodes
                .iter()
                .filter(|node| matches!(node.kind, valang::NodeKind::Resource(_)))
                .count() as u32
        })
        .unwrap_or(0);

    PlanSummary {
        symbol_count: composition.symbols.len() as u32,
        blueprint_count,
        parallel_path_count: paths_of(composition).len() as u32,
        unit_count: units_of(composition, components).len() as u32,
    }
}

/// Independent chains through the drawing, source to terminal, named by the
/// symbol ids the client sent so the canvas can highlight one.
pub fn paths_of(composition: &Composition) -> Vec<PlanPath> {
    let edges = composition
        .links
        .iter()
        .map(|link| {
            (
                link.id.as_str(),
                link.from_symbol_id.as_str(),
                link.to_symbol_id.as_str(),
            )
        })
        .collect::<Vec<_>>();
    let feedback = feedback_link_ids(&edges);
    let mut outgoing: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    let mut has_incoming: BTreeSet<&str> = BTreeSet::new();
    for link in &composition.links {
        if feedback.contains(link.id.as_str()) {
            continue;
        }
        outgoing
            .entry(link.from_symbol_id.as_str())
            .or_default()
            .push(link.to_symbol_id.as_str());
        has_incoming.insert(link.to_symbol_id.as_str());
    }

    let labels: BTreeMap<&str, &str> = composition
        .symbols
        .iter()
        .map(|symbol| (symbol.id.as_str(), symbol.label.as_str()))
        .collect();

    // Chains are collected first and turned into paths afterwards, so the
    // walk borrows nothing it also writes to.
    let mut chains: Vec<Vec<&str>> = Vec::new();
    for symbol in &composition.symbols {
        if has_incoming.contains(symbol.id.as_str()) {
            continue;
        }
        walk(
            symbol.id.as_str(),
            &mut Vec::new(),
            &outgoing,
            &mut |chain| chains.push(chain.to_vec()),
        );
    }

    chains
        .into_iter()
        .enumerate()
        .map(|(index, chain)| {
            let terminal = chain.last().copied().unwrap_or_default();
            PlanPath {
                id: format!("path_{}", index + 1),
                symbol_ids: chain.iter().map(|id| (*id).to_owned()).collect(),
                terminal_label: labels.get(terminal).copied().unwrap_or_default().to_owned(),
            }
        })
        .collect()
}

fn walk<'a>(
    id: &'a str,
    trail: &mut Vec<&'a str>,
    outgoing: &BTreeMap<&'a str, Vec<&'a str>>,
    emit: &mut impl FnMut(&[&'a str]),
) {
    if trail.contains(&id) {
        return;
    }
    trail.push(id);
    match outgoing.get(id) {
        None => emit(trail),
        Some(next) if next.is_empty() => emit(trail),
        Some(next) => {
            for child in next {
                walk(child, trail, outgoing, emit);
            }
        }
    }
    trail.pop();
}

/// What would actually be started. Resident pieces are their own units
/// because they outlive the work that flows through them.
pub fn units_of(composition: &Composition, components: &ComponentMap) -> Vec<PlanUnit> {
    let mut pools: BTreeMap<&str, Vec<&ProtoSymbol>> = BTreeMap::new();
    let mut units = Vec::new();

    for symbol in &composition.symbols {
        let Some(release) = catalog::find(&symbol.catalog_ref, components) else {
            continue;
        };
        let item = &release.catalog();
        if item.execution_mode == valle_core::components::ComponentExecutionMode::Resident {
            units.push(PlanUnit {
                id: format!("unit_{}", symbol.id),
                label: symbol.label.clone(),
                symbol_ids: vec![symbol.id.clone()],
                resident: true,
                replicas: 1,
            });
        } else {
            pools.entry(&item.default_pool).or_default().push(symbol);
        }
    }

    for (pool, symbols) in pools {
        units.push(PlanUnit {
            id: format!("unit_{pool}"),
            label: pool.to_owned(),
            symbol_ids: symbols.iter().map(|symbol| symbol.id.clone()).collect(),
            resident: false,
            replicas: 1,
        });
    }
    units
}

pub fn symbol_anchor(symbol_id: &str) -> Anchor {
    Anchor {
        target: Some(Target::SymbolId(symbol_id.to_owned())),
        symbol_id_for_setting: String::new(),
    }
}

pub fn is_blank(value: &prost_types::Value) -> bool {
    use prost_types::value::Kind;

    match &value.kind {
        None | Some(Kind::NullValue(_)) => true,
        Some(Kind::StringValue(text)) => text.trim().is_empty(),
        Some(Kind::ListValue(list)) => list.values.iter().all(is_blank),
        _ => false,
    }
}
