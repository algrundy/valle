//! `BuildService`: backs the visual system/world builder.
//!
//! Every response here comes from actually compiling a world's Valang
//! source with the real compiler (`valang::compile`) and deriving a graph
//! from the resulting manifest — nothing is hand-authored fixture JSON, the
//! same discipline the rest of `vapi` already follows for query execution.

use std::collections::{BTreeMap, BTreeSet};

use tonic::{Request, Response, Status};
use valang::{BlueprintRef, ValangManifest, WorldManifest, compile};

use crate::{
    AppState,
    proto::{
        BuildEdge, BuildNode, BuildNodeKind, GetSystemGraphRequest, ListWorldsRequest,
        ListWorldsResponse, QueryDiagnostic, SystemGraph, SystemValidation, ValidateSystemRequest,
        WorldSummary, build_service_server::BuildService,
    },
    worlds::{self, WorldFixture},
};

#[derive(Clone)]
pub struct BuildApi(pub AppState);

#[tonic::async_trait]
impl BuildService for BuildApi {
    async fn list_worlds(
        &self,
        _request: Request<ListWorldsRequest>,
    ) -> Result<Response<ListWorldsResponse>, Status> {
        let worlds = worlds::WORLDS
            .iter()
            .map(|fixture| {
                let graph = graph_for(fixture);
                WorldSummary {
                    id: fixture.id.into(),
                    label: fixture.label.into(),
                    valid: graph.valid,
                    system_count: graph
                        .nodes
                        .iter()
                        .filter(|node| node.kind == BuildNodeKind::System as i32)
                        .count() as u32,
                    blueprint_count: graph.blueprint_count,
                }
            })
            .collect();
        Ok(Response::new(ListWorldsResponse { worlds }))
    }

    async fn get_system_graph(
        &self,
        request: Request<GetSystemGraphRequest>,
    ) -> Result<Response<SystemGraph>, Status> {
        let world_id = request.into_inner().world_id;
        let fixture = worlds::find(&world_id)
            .ok_or_else(|| Status::not_found(format!("unknown world `{world_id}`")))?;
        Ok(Response::new(graph_for(fixture)))
    }

    async fn validate_system(
        &self,
        request: Request<ValidateSystemRequest>,
    ) -> Result<Response<SystemValidation>, Status> {
        let world_id = request.into_inner().world_id;
        let fixture = worlds::find(&world_id)
            .ok_or_else(|| Status::not_found(format!("unknown world `{world_id}`")))?;
        let response = match compile(fixture.source, worlds::compile_options()) {
            Ok(manifest) => SystemValidation {
                valid: true,
                diagnostics: vec![],
                manifest_digest: manifest.manifest_digest,
            },
            Err(error) => SystemValidation {
                valid: false,
                diagnostics: vec![compile_diagnostic(&error.to_string())],
                manifest_digest: String::new(),
            },
        };
        Ok(Response::new(response))
    }
}

/// Compiles one world fixture end to end and always returns a `SystemGraph`
/// — a compile failure surfaces as `valid: false` plus a diagnostic, the
/// same "never mock, always show the real outcome" pattern `QueryApi` uses.
fn graph_for(fixture: &WorldFixture) -> SystemGraph {
    match compile(fixture.source, worlds::compile_options()) {
        Ok(manifest) => match manifest.worlds.iter().find(|world| world.id == fixture.id) {
            Some(world) => assemble(&manifest, world, fixture.label),
            None => SystemGraph {
                world_id: fixture.id.into(),
                world_label: fixture.label.into(),
                valid: false,
                nodes: vec![],
                edges: vec![],
                blueprint_count: 0,
                parallel_path_count: 0,
                diagnostics: vec![compile_diagnostic(&format!(
                    "compiled source declares no world named `{}`",
                    fixture.id
                ))],
            },
        },
        Err(error) => SystemGraph {
            world_id: fixture.id.into(),
            world_label: fixture.label.into(),
            valid: false,
            nodes: vec![],
            edges: vec![],
            blueprint_count: 0,
            parallel_path_count: 0,
            diagnostics: vec![compile_diagnostic(&error.to_string())],
        },
    }
}

fn compile_diagnostic(message: &str) -> QueryDiagnostic {
    QueryDiagnostic {
        code: "compile_error".into(),
        message: message.into(),
        field: String::new(),
    }
}

/// Tracks what's known about one blueprint/fact reference as systems are
/// walked: whether anything reads it, whether anything writes it, and
/// whether a `fact-compiler` system is among its writers.
struct BlueprintMeta {
    reference: BlueprintRef,
    read: bool,
    written: bool,
    is_fact: bool,
}

/// Builds the builder canvas for one already-resolved world: a node per
/// bound system, a node per blueprint/fact any of those systems reads or
/// writes, read/write edges between them, and the two summary counts the
/// canvas header shows.
///
/// `parallel_path_count` counts blueprints that are written but never read
/// by another system in the same world — the world's independent terminal
/// outputs, i.e. what actually fans out into separately-running branches.
fn assemble(manifest: &ValangManifest, world: &WorldManifest, label: &str) -> SystemGraph {
    let systems = manifest
        .systems
        .iter()
        .map(|system| (system.id.as_str(), system))
        .collect::<BTreeMap<_, _>>();

    let mut nodes = Vec::new();
    let mut edges = Vec::new();
    let mut blueprints: BTreeMap<String, BlueprintMeta> = BTreeMap::new();

    for binding in &world.systems {
        // A world binding that names a system missing from this manifest
        // would already fail deployment planning elsewhere; the builder
        // canvas just skips it rather than duplicating that validation.
        let Some(system) = systems.get(binding.system.as_str()).copied() else {
            continue;
        };
        nodes.push(BuildNode {
            id: system.id.clone(),
            label: system.id.clone(),
            kind: BuildNodeKind::System as i32,
            role: system.role.clone().unwrap_or_default(),
            detail: system.uses.render(),
        });

        // `reads` and the `match` composition query are both read-edges
        // into this system; fold them into one deduplicated set before
        // drawing edges, same as valled's deployment topology builder.
        let reads = system
            .reads
            .iter()
            .cloned()
            .chain(match_names(&system.r#match.all))
            .chain(match_names(&system.r#match.any))
            .chain(match_names(&system.r#match.changed))
            .collect::<BTreeSet<_>>();

        for reference in &reads {
            let id = reference.render();
            blueprints
                .entry(id.clone())
                .or_insert_with(|| BlueprintMeta {
                    reference: reference.clone(),
                    read: false,
                    written: false,
                    is_fact: false,
                })
                .read = true;
            edges.push(BuildEdge {
                source_id: id,
                target_id: system.id.clone(),
            });
        }
        for reference in &system.writes {
            let id = reference.render();
            let meta = blueprints.entry(id.clone()).or_insert_with(|| BlueprintMeta {
                reference: reference.clone(),
                read: false,
                written: false,
                is_fact: false,
            });
            meta.written = true;
            if system.role.as_deref() == Some("fact-compiler") {
                meta.is_fact = true;
            }
            edges.push(BuildEdge {
                source_id: system.id.clone(),
                target_id: id,
            });
        }
    }

    let parallel_path_count = blueprints
        .values()
        .filter(|meta| meta.written && !meta.read)
        .count() as u32;

    for (id, meta) in &blueprints {
        nodes.push(BuildNode {
            id: id.clone(),
            label: meta.reference.name.clone(),
            kind: BuildNodeKind::Blueprint as i32,
            role: if meta.is_fact { "fact".into() } else { "data".into() },
            detail: meta.reference.version.clone().unwrap_or_default(),
        });
    }

    edges.sort_by(|left, right| (&left.source_id, &left.target_id).cmp(&(&right.source_id, &right.target_id)));
    edges.dedup_by(|left, right| left.source_id == right.source_id && left.target_id == right.target_id);

    SystemGraph {
        world_id: world.id.clone(),
        world_label: label.into(),
        valid: true,
        nodes,
        edges,
        blueprint_count: blueprints.len() as u32,
        parallel_path_count,
        diagnostics: vec![],
    }
}

fn match_names(names: &[String]) -> impl Iterator<Item = BlueprintRef> + '_ {
    names.iter().cloned().map(BlueprintRef::unversioned)
}
