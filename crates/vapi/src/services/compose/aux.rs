use std::collections::{BTreeMap, BTreeSet};

use valang::{ValangManifest, WorldManifest, derive_world_graph};

use crate::{
    catalog,
    proto::{
        Anchor, Composition, CompositionPlan, Diagnostic, PlanPath, PlanSummary, PlanUnit,
        Severity, Symbol as ProtoSymbol, anchor::Target,
    },
    services::compose::{feedback::feedback_link_ids, proto::Lowering},
    vgate::ComponentMap,
};

pub fn document_key(space_id: &str, composition_id: &str) -> String {
    format!("{space_id}/{composition_id}")
}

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

/// Settings become `with:` entries. Only scalars and string lists cross the
/// contract, so this stays total — there is no shape here that can fail.
pub fn settings_block(symbol: &ProtoSymbol) -> Vec<String> {
    let Some(settings) = &symbol.settings else {
        return vec![];
    };
    let mut lines = Vec::new();
    for (key, value) in &settings.fields {
        let rendered = match &value.kind {
            Some(prost_types::value::Kind::StringValue(text)) if !text.trim().is_empty() => {
                format!("\"{}\"", escape(text))
            }
            Some(prost_types::value::Kind::NumberValue(number)) => {
                if number.fract() == 0.0 {
                    format!("{}", *number as i64)
                } else {
                    continue;
                }
            }
            Some(prost_types::value::Kind::BoolValue(flag)) => flag.to_string(),
            Some(prost_types::value::Kind::ListValue(list)) => {
                let items: Vec<String> = list
                    .values
                    .iter()
                    .filter_map(|item| match &item.kind {
                        Some(prost_types::value::Kind::StringValue(text)) => {
                            Some(format!("\"{}\"", escape(text)))
                        }
                        _ => None,
                    })
                    .collect();
                if items.is_empty() {
                    continue;
                }
                format!("[{}]", items.join(", "))
            }
            _ => continue,
        };
        lines.push(format!("{}: {rendered}", slug(key, "setting")));
    }
    lines
}

pub fn escape(text: &str) -> String {
    text.replace('\\', "\\\\").replace('"', "\\\"")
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
        let item = &release.descriptor.catalog;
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
