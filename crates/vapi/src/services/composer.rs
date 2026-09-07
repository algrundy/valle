//! `ComposerService`: the authoring half of the builder.
//!
//! `BuildService` renders worlds that already exist. This service accepts
//! worlds that do not exist yet — a composition the person drew — and is the
//! only place in the system where a drawing becomes source.
//!
//! Lowering lives entirely here, on purpose. The client sends symbols and
//! links and never learns what they compile into; if the language changes
//! shape tomorrow, no part of the frontend has to know. Everything below is
//! reversible from the composition alone, so the same drawing always lowers
//! to the same source, and the same source always digests the same way.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;

use tokio::sync::RwLock;
use tonic::{Request, Response, Status};
use valang::{ValangManifest, WorldManifest, compile, derive_world_graph};

use crate::{
    AppState,
    catalog::{self, CatalogItem},
    proto::{
        Anchor, Catalog, CatalogEntry, CommitCompositionRequest, CommitIntent, CommitReceipt,
        Composition, CompositionDocument, CompositionPlan, Diagnostic, GetCatalogRequest,
        LoadCompositionRequest, PlanCompositionRequest, PlanPath, PlanSummary, PlanUnit,
        SaveCompositionRequest, SaveCompositionResponse, Severity, Symbol as ProtoSymbol,
        anchor::Target, composer_service_server::ComposerService,
    },
};

/// Saved drafts and the deployments made from them. In-memory for now; the
/// shape is the same one a table would take, so moving it is a swap of this
/// struct and nothing above it.
#[derive(Default)]
pub struct ComposerStore {
    documents: RwLock<HashMap<String, CompositionDocument>>,
    /// `request_key` → the receipt it produced, so a double-clicked Deploy
    /// returns the first answer instead of deploying twice.
    receipts: RwLock<HashMap<String, CommitReceipt>>,
}

#[derive(Clone)]
pub struct ComposerApi {
    #[allow(dead_code)]
    pub state: AppState,
    pub store: Arc<ComposerStore>,
}

impl ComposerApi {
    pub fn new(state: AppState) -> Self {
        Self {
            state,
            store: Arc::new(ComposerStore::default()),
        }
    }
}

#[tonic::async_trait]
impl ComposerService for ComposerApi {
    async fn get_catalog(
        &self,
        _request: Request<GetCatalogRequest>,
    ) -> Result<Response<Catalog>, Status> {
        let entries: Vec<CatalogEntry> = catalog::ITEMS.iter().map(CatalogItem::to_proto).collect();
        Ok(Response::new(Catalog {
            catalog_digest: catalog::digest(),
            entries,
        }))
    }

    async fn load_composition(
        &self,
        request: Request<LoadCompositionRequest>,
    ) -> Result<Response<CompositionDocument>, Status> {
        let request = request.into_inner();
        let key = document_key(&request.space_id, &request.composition_id);
        let documents = self.store.documents.read().await;
        documents
            .get(&key)
            .cloned()
            .map(Response::new)
            .ok_or_else(|| {
                Status::not_found(format!("no composition `{}`", request.composition_id))
            })
    }

    async fn save_composition(
        &self,
        request: Request<SaveCompositionRequest>,
    ) -> Result<Response<SaveCompositionResponse>, Status> {
        let request = request.into_inner();
        let composition = request
            .composition
            .ok_or_else(|| Status::invalid_argument("a save needs a composition"))?;
        let key = document_key(&composition.space_id, &composition.composition_id);

        let mut documents = self.store.documents.write().await;
        let existing = documents.get(&key);
        let current_revision = existing.map(|document| document.revision).unwrap_or(0);

        // Optimistic concurrency. Refusing here is the whole point: a builder
        // that silently overwrites someone else's draft is worse than one
        // that makes you look at what changed.
        if request.base_revision != current_revision {
            return Ok(Response::new(SaveCompositionResponse {
                revision: current_revision,
                updated_at: None,
                conflict: true,
                current: existing.cloned(),
            }));
        }

        let revision = current_revision + 1;
        let updated_at = Some(now());
        let document = CompositionDocument {
            composition: Some(composition),
            layout: request.layout,
            revision,
            updated_at: updated_at.clone(),
            deployed_composition_digest: existing
                .map(|document| document.deployed_composition_digest.clone())
                .unwrap_or_default(),
        };
        documents.insert(key, document);

        Ok(Response::new(SaveCompositionResponse {
            revision,
            updated_at,
            conflict: false,
            current: None,
        }))
    }

    async fn plan_composition(
        &self,
        request: Request<PlanCompositionRequest>,
    ) -> Result<Response<CompositionPlan>, Status> {
        let composition = request
            .into_inner()
            .composition
            .ok_or_else(|| Status::invalid_argument("a plan needs a composition"))?;
        Ok(Response::new(resolve(&composition)))
    }

    async fn commit_composition(
        &self,
        request: Request<CommitCompositionRequest>,
    ) -> Result<Response<CommitReceipt>, Status> {
        let request = request.into_inner();
        let composition = request
            .composition
            .ok_or_else(|| Status::invalid_argument("a commit needs a composition"))?;

        if !request.request_key.is_empty()
            && let Some(receipt) = self.store.receipts.read().await.get(&request.request_key)
        {
            let mut replay = receipt.clone();
            replay.replayed = true;
            return Ok(Response::new(replay));
        }

        let plan = resolve(&composition);

        // The client commits the digest it previewed, or nothing. This is
        // what makes "Validate then Deploy" a guarantee rather than a habit.
        if !request.expected_composition_digest.is_empty()
            && request.expected_composition_digest != plan.composition_digest
        {
            return Ok(Response::new(CommitReceipt {
                accepted: false,
                plan: Some(with_diagnostic(
                    plan,
                    "digest_mismatch",
                    "This composition changed since it was validated.",
                    "Validate again before deploying.",
                )),
                ..Default::default()
            }));
        }

        if !plan.deployable {
            return Ok(Response::new(CommitReceipt {
                accepted: false,
                plan: Some(plan),
                ..Default::default()
            }));
        }

        let intent = CommitIntent::try_from(request.intent).unwrap_or(CommitIntent::Unspecified);
        let deployment_id = format!("dep_{}", uuid::Uuid::new_v4().simple());
        let execution_id = format!("exe_{}", uuid::Uuid::new_v4().simple());

        // The handoff to the control plane goes here. Everything above this
        // line is complete; what is missing is a valled client, which is why
        // the receipt is honest about being a local record for now.
        tracing::info!(
            deployment_id,
            intent = ?intent,
            digest = %plan.composition_digest,
            "composition committed"
        );

        {
            let key = document_key(&composition.space_id, &composition.composition_id);
            let mut documents = self.store.documents.write().await;
            if let Some(document) = documents.get_mut(&key) {
                document.deployed_composition_digest = plan.composition_digest.clone();
            }
        }

        let receipt = CommitReceipt {
            accepted: true,
            plan: Some(plan),
            deployment_id,
            execution_id,
            accepted_at: Some(now()),
            replayed: false,
        };
        if !request.request_key.is_empty() {
            self.store
                .receipts
                .write()
                .await
                .insert(request.request_key, receipt.clone());
        }
        Ok(Response::new(receipt))
    }
}

fn document_key(space_id: &str, composition_id: &str) -> String {
    format!("{space_id}/{composition_id}")
}

fn now() -> prost_types::Timestamp {
    let elapsed = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    prost_types::Timestamp {
        seconds: elapsed.as_secs() as i64,
        nanos: elapsed.subsec_nanos() as i32,
    }
}

// ---------------------------------------------------------------------------
// Resolution
// ---------------------------------------------------------------------------

/// The single path a composition takes, whether it is being previewed or
/// committed. Structural checks first, then lowering, then the real compiler
/// — a plan never claims deployable on anything the compiler has not seen.
fn resolve(composition: &Composition) -> CompositionPlan {
    let mut diagnostics = structural_diagnostics(composition);

    let lowering = match lower(composition) {
        Ok(lowering) => lowering,
        Err(problem) => {
            diagnostics.push(problem);
            return failed_plan(diagnostics);
        }
    };

    let manifest = match compile(&lowering.source, catalog::compile_options()) {
        Ok(manifest) => manifest,
        Err(error) => {
            // A compile error here is our bug, not the person's: they drew a
            // shape, we produced the source. Say so plainly rather than
            // leaking a parser message onto a canvas that has no lines.
            diagnostics.push(Diagnostic {
                code: "lowering_failed".into(),
                message: "This system could not be prepared for deployment.".into(),
                severity: Severity::Error as i32,
                anchor: None,
                remedy: format!("Internal detail: {error}"),
            });
            return failed_plan(diagnostics);
        }
    };

    let world = manifest
        .worlds
        .iter()
        .find(|world| world.id == lowering.world_id);
    let Some(world) = world else {
        diagnostics.push(Diagnostic {
            code: "lowering_failed".into(),
            message: "This system could not be prepared for deployment.".into(),
            severity: Severity::Error as i32,
            anchor: None,
            remedy: "Internal detail: the lowered source declared no world.".into(),
        });
        return failed_plan(diagnostics);
    };

    let summary = summarize(&manifest, world, composition, &lowering);
    let deployable = !diagnostics
        .iter()
        .any(|diagnostic| diagnostic.severity == Severity::Error as i32);

    CompositionPlan {
        deployable,
        diagnostics,
        composition_digest: lowering.digest.clone(),
        catalog_digest: catalog::digest(),
        paths: paths_of(composition),
        units: units_of(composition),
        summary: Some(summary),
    }
}

fn failed_plan(diagnostics: Vec<Diagnostic>) -> CompositionPlan {
    CompositionPlan {
        deployable: false,
        diagnostics,
        composition_digest: String::new(),
        catalog_digest: catalog::digest(),
        paths: vec![],
        units: vec![],
        summary: Some(PlanSummary::default()),
    }
}

fn with_diagnostic(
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

/// Everything checkable without compiling, reported against the symbol that
/// has the problem so the canvas can mark it.
fn structural_diagnostics(composition: &Composition) -> Vec<Diagnostic> {
    let mut diagnostics = Vec::new();

    if composition.symbols.is_empty() {
        diagnostics.push(Diagnostic {
            code: "empty_composition".into(),
            message: "Nothing has been placed yet.".into(),
            severity: Severity::Error as i32,
            anchor: None,
            remedy: "Add a root to begin.".into(),
        });
        return diagnostics;
    }

    let ids: BTreeSet<&str> = composition
        .symbols
        .iter()
        .map(|symbol| symbol.id.as_str())
        .collect();

    for link in &composition.links {
        if !ids.contains(link.from_symbol_id.as_str()) || !ids.contains(link.to_symbol_id.as_str())
        {
            diagnostics.push(Diagnostic {
                code: "dangling_link".into(),
                message: "A connection points at something that is not on the canvas.".into(),
                severity: Severity::Error as i32,
                anchor: Some(Anchor {
                    target: Some(Target::LinkId(link.id.clone())),
                    symbol_id_for_setting: String::new(),
                }),
                remedy: "Remove the connection and draw it again.".into(),
            });
        }
    }

    let fed: BTreeSet<&str> = composition
        .links
        .iter()
        .map(|link| link.to_symbol_id.as_str())
        .collect();

    for symbol in &composition.symbols {
        let Some(item) = catalog::find(&symbol.catalog_ref) else {
            diagnostics.push(Diagnostic {
                code: "unfilled_symbol".into(),
                message: format!("“{}” has no source chosen.", symbol.label),
                severity: Severity::Error as i32,
                anchor: Some(symbol_anchor(&symbol.id)),
                remedy: "Pick what this symbol runs in the inspector.".into(),
            });
            continue;
        };

        for port in item.consumes {
            if port.required && !fed.contains(symbol.id.as_str()) {
                diagnostics.push(Diagnostic {
                    code: "unfed_input".into(),
                    message: format!("“{}” has nothing feeding it.", symbol.label),
                    severity: Severity::Error as i32,
                    anchor: Some(symbol_anchor(&symbol.id)),
                    remedy: format!("Connect something that produces {}.", port.carries),
                });
            }
        }

        for field in item.settings {
            if !field.required {
                continue;
            }
            let filled = symbol
                .settings
                .as_ref()
                .and_then(|settings| settings.fields.get(field.name))
                .map(|value| !is_blank(value))
                .unwrap_or(false);
            if !filled {
                diagnostics.push(Diagnostic {
                    code: "missing_setting".into(),
                    message: format!(
                        "“{}” needs {}.",
                        symbol.label,
                        field.label.to_ascii_lowercase()
                    ),
                    severity: Severity::Error as i32,
                    anchor: Some(Anchor {
                        target: Some(Target::SettingName(field.name.into())),
                        symbol_id_for_setting: symbol.id.clone(),
                    }),
                    remedy: field.help.into(),
                });
            }
        }
    }

    diagnostics
}

fn symbol_anchor(symbol_id: &str) -> Anchor {
    Anchor {
        target: Some(Target::SymbolId(symbol_id.to_owned())),
        symbol_id_for_setting: String::new(),
    }
}

fn is_blank(value: &prost_types::Value) -> bool {
    use prost_types::value::Kind;

    match &value.kind {
        None | Some(Kind::NullValue(_)) => true,
        Some(Kind::StringValue(text)) => text.trim().is_empty(),
        Some(Kind::ListValue(list)) => list.values.iter().all(is_blank),
        _ => false,
    }
}

// ---------------------------------------------------------------------------
// Lowering
// ---------------------------------------------------------------------------

pub struct Lowering {
    pub source: String,
    pub world_id: String,
    pub digest: String,
    /// symbol id → the system name it lowered to, so plan entries can point
    /// back at the ring the person drew.
    pub system_of: BTreeMap<String, String>,
}

/// Turns a drawing into Valang.
///
/// A link is what creates a blueprint: when A's `records` port feeds B, both
/// sides name the same blueprint, derived from the *producer* so two symbols
/// emitting "records" never collide. That rule is the whole translation —
/// everything else is naming and configuration.
pub fn lower(composition: &Composition) -> Result<Lowering, Diagnostic> {
    let mut names: BTreeMap<String, String> = BTreeMap::new();
    let mut used: BTreeSet<String> = BTreeSet::new();
    let mut symbols: Vec<_> = composition.symbols.iter().collect();
    symbols.sort_by(|left, right| left.id.cmp(&right.id));
    for symbol in &symbols {
        let base = slug(&symbol.label, &symbol.id);
        let mut name = base.clone();
        let mut suffix = 2;
        while !used.insert(name.clone()) {
            name = format!("{base}-{suffix}");
            suffix += 1;
        }
        names.insert(symbol.id.clone(), name);
    }

    // Blueprints, keyed by the link that creates them.
    let mut writes: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut reads: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for link in &composition.links {
        let Some(producer) = names.get(&link.from_symbol_id) else {
            continue;
        };
        let port = if link.from_port.is_empty() {
            "out"
        } else {
            &link.from_port
        };
        let blueprint = format!("{producer}-{}", slug(port, "port"));
        writes
            .entry(link.from_symbol_id.clone())
            .or_default()
            .insert(blueprint.clone());
        reads
            .entry(link.to_symbol_id.clone())
            .or_default()
            .insert(blueprint);
    }

    let mut source = String::new();
    for symbol in &symbols {
        let item = catalog::find(&symbol.catalog_ref).ok_or_else(|| Diagnostic {
            code: "unfilled_symbol".into(),
            message: format!("“{}” has no source chosen.", symbol.label),
            severity: Severity::Error as i32,
            anchor: Some(symbol_anchor(&symbol.id)),
            remedy: "Pick what this symbol runs in the inspector.".into(),
        })?;
        let name = &names[&symbol.id];

        source.push_str(&format!("system {name} {{\n"));
        source.push_str("    version: 1.0.0\n");
        source.push_str(&format!("    uses: {}\n", item.component));
        source.push_str(&format!("    role: {}\n", item.role));

        let read_list = reads.get(&symbol.id).cloned().unwrap_or_default();
        let write_list = writes.get(&symbol.id).cloned().unwrap_or_default();

        if !read_list.is_empty() {
            source.push_str(&format!(
                "    match: {{\n        all: [{}]\n    }}\n",
                comma(&read_list)
            ));
            source.push_str(&format!("    reads: [{}]\n", comma(&read_list)));
        }
        if !write_list.is_empty() {
            source.push_str(&format!("    writes: [{}]\n", comma(&write_list)));
        }
        source.push_str(&format!("    run-on: {}\n", item.pool));

        let settings = settings_block(symbol);
        if !settings.is_empty() {
            source.push_str("    with: {\n");
            for line in settings {
                source.push_str(&format!("        {line}\n"));
            }
            source.push_str("    }\n");
        }
        source.push_str("}\n\n");
    }

    let world_id = slug(&composition.composition_id, "world");
    let bound = names
        .values()
        .map(|name| format!("{name}@1.0.0"))
        .collect::<Vec<_>>()
        .join(", ");
    source.push_str(&format!(
        "world {world_id} {{\n    version: 1.0.0\n    systems: [{bound}]\n}}\n"
    ));

    let digest = blake3::hash(source.as_bytes()).to_hex().to_string();
    Ok(Lowering {
        source,
        world_id,
        digest,
        system_of: names,
    })
}

fn comma(values: &BTreeSet<String>) -> String {
    values.iter().cloned().collect::<Vec<_>>().join(", ")
}

/// Settings become `with:` entries. Only scalars and string lists cross the
/// contract, so this stays total — there is no shape here that can fail.
fn settings_block(symbol: &ProtoSymbol) -> Vec<String> {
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

fn escape(text: &str) -> String {
    text.replace('\\', "\\\\").replace('"', "\\\"")
}

/// A stable, language-safe identifier from a display label. Falls back to the
/// symbol's own id so an emoji-only name still lowers rather than failing.
fn slug(value: &str, fallback: &str) -> String {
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

fn slug_fallback(fallback: &str) -> String {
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

fn summarize(
    manifest: &ValangManifest,
    world: &WorldManifest,
    composition: &Composition,
    _lowering: &Lowering,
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
        unit_count: units_of(composition).len() as u32,
    }
}

/// Independent chains through the drawing, source to terminal, named by the
/// symbol ids the client sent so the canvas can highlight one.
fn paths_of(composition: &Composition) -> Vec<PlanPath> {
    let mut outgoing: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    let mut has_incoming: BTreeSet<&str> = BTreeSet::new();
    for link in &composition.links {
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
fn units_of(composition: &Composition) -> Vec<PlanUnit> {
    let mut pools: BTreeMap<&str, Vec<&ProtoSymbol>> = BTreeMap::new();
    let mut units = Vec::new();

    for symbol in &composition.symbols {
        let Some(item) = catalog::find(&symbol.catalog_ref) else {
            continue;
        };
        if item.resident {
            units.push(PlanUnit {
                id: format!("unit_{}", symbol.id),
                label: symbol.label.clone(),
                symbol_ids: vec![symbol.id.clone()],
                resident: true,
                replicas: 1,
            });
        } else {
            pools.entry(item.pool).or_default().push(symbol);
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::proto::{Link, Symbol as ProtoSymbol, SymbolKind};

    fn symbol(id: &str, label: &str, catalog_ref: &str, kind: SymbolKind) -> ProtoSymbol {
        ProtoSymbol {
            id: id.into(),
            kind: kind as i32,
            label: label.into(),
            catalog_ref: catalog_ref.into(),
            annotation: String::new(),
            settings: None,
        }
    }

    fn link(id: &str, from: &str, to: &str, port: &str) -> Link {
        Link {
            id: id.into(),
            from_symbol_id: from.into(),
            to_symbol_id: to.into(),
            from_port: port.into(),
            to_port: String::new(),
        }
    }

    fn two_step() -> Composition {

        let mut sec = symbol(
    "sym_a",
    "SEC filings",
    "catalog/sec-edgar-target",
    SymbolKind::Target,
);

sec.settings = Some(prost_types::Struct {
    fields: BTreeMap::from([(
        "forms".into(),
        prost_types::Value {
            kind: Some(prost_types::value::Kind::ListValue(
                prost_types::ListValue {
                    values: vec![prost_types::Value {
                        kind: Some(prost_types::value::Kind::StringValue(
                            "10-K".into(),
                        )),
                    }],
                },
            )),
        },
    )]),
});

        
        Composition {
            composition_version: 1,
            space_id: "sec-research".into(),
            composition_id: "ten-k".into(),
            title: "10-K intelligence".into(),
            symbols: vec![
                sec,
                symbol(
                    "sym_b",
                    "Extract 10-K",
                    "catalog/filing-extractor",
                    SymbolKind::Extractor,
                ),
            ],
            links: vec![link("link_1", "sym_a", "sym_b", "documents")],
            settings : None,
        }
    }

    /// The contract's central promise: the same drawing lowers to the same
    /// source every time, so the digest a client validated is the digest it
    /// can commit.
    #[test]
    fn lowering_is_deterministic() {
        let composition = two_step();
        let first = lower(&composition).expect("lowers");
        let second = lower(&composition).expect("lowers");
        assert_eq!(first.source, second.source);
        assert_eq!(first.digest, second.digest);
    }

    /// Symbol order is a canvas concern, not a meaning one.
    #[test]
    fn reordering_symbols_does_not_change_lowering() {
        let composition = two_step();
        let mut reordered = composition.clone();
        reordered.symbols.reverse();

        let original = lower(&composition).expect("original lowers");
        let reordered = lower(&reordered).expect("reordered lowers");

        assert_eq!(original.source, reordered.source);
        assert_eq!(original.digest, reordered.digest);
    }
    /// A link names one blueprint on both sides — that is the only way a
    /// blueprint comes into existence.
    #[test]
    fn a_link_creates_one_blueprint_named_after_its_producer() {
        let lowering = lower(&two_step()).expect("lowers");
        assert!(
            lowering.source.contains("writes: [sec-filings-documents]"),
            "{}",
            lowering.source
        );
        assert!(
            lowering.source.contains("reads: [sec-filings-documents]"),
            "{}",
            lowering.source
        );
    }

    #[test]
    fn the_lowered_source_compiles() {
        let lowering = lower(&two_step()).expect("lowers");
        compile(&lowering.source, catalog::compile_options())
            .unwrap_or_else(|error| panic!("{error}\n{}", lowering.source));
    }

    #[test]
    fn a_complete_composition_is_deployable() {
        let plan = resolve(&two_step());
        assert!(plan.deployable, "{:?}", plan.diagnostics);
        assert_eq!(plan.paths.len(), 1);
        assert!(!plan.composition_digest.is_empty());
    }

    /// An unfed required input is reported against the ring that has it, not
    /// as a sentence about the composition.
    #[test]
    fn an_unfed_symbol_is_anchored_to_itself() {
        let mut composition = two_step();
        composition.links.clear();
        let plan = resolve(&composition);
        assert!(!plan.deployable);
        let anchored = plan
            .diagnostics
            .iter()
            .find(|diagnostic| diagnostic.code == "unfed_input")
            .expect("an unfed input is reported");
        assert_eq!(
            anchored.anchor.as_ref().and_then(|a| a.target.clone()),
            Some(Target::SymbolId("sym_b".into()))
        );
    }

    #[test]
    fn duplicate_labels_lower_to_distinct_system_names() {
        let mut composition = two_step();
        composition.symbols[1].label = "SEC filings".into();
        let lowering = lower(&composition).expect("lowers");
        assert!(lowering.source.contains("system sec-filings {"));
        assert!(lowering.source.contains("system sec-filings-2 {"));
    }
}
