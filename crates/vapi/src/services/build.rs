//! `BuildService`: backs the visual system/world builder.
//!
//! Every response here comes from actually compiling a world's Valang
//! source with the real compiler (`valang::compile`) and deriving a graph
//! from the resulting manifest with `valang::graph` — nothing is
//! hand-authored fixture JSON, the same discipline the rest of `vapi`
//! already follows for query execution.

use tonic::{Request, Response, Status};
use valang::{GraphError, NodeKind, ValangManifest, WorldManifest, compile, derive_world_graph};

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

fn graph_diagnostic(error: &GraphError) -> QueryDiagnostic {
    QueryDiagnostic {
        code: "graph_error".into(),
        message: error.to_string(),
        field: String::new(),
    }
}

/// Builds the builder canvas for one already-resolved world by deriving the
/// shared Valang world graph and translating it into canvas protobufs: a
/// node per bound system, a node per blueprint/fact any of those systems
/// reads or writes, read/write edges between them, and the two summary
/// counts the canvas header shows.
///
/// `parallel_path_count` counts blueprints that are written but never read
/// by another system in the same world — the world's independent terminal
/// outputs, i.e. what actually fans out into separately-running branches.
fn assemble(manifest: &ValangManifest, world: &WorldManifest, label: &str) -> SystemGraph {
    let graph = match derive_world_graph(manifest, world) {
        Ok(graph) => graph,
        Err(error) => {
            return SystemGraph {
                world_id: world.id.clone(),
                world_label: label.into(),
                valid: false,
                nodes: vec![],
                edges: vec![],
                blueprint_count: 0,
                parallel_path_count: 0,
                diagnostics: vec![graph_diagnostic(&error)],
            };
        }
    };

    let mut system_nodes = Vec::new();
    let mut blueprint_nodes = Vec::new();
    let mut parallel_path_count = 0;
    for node in &graph.nodes {
        match &node.kind {
            NodeKind::World(_) => {}
            NodeKind::System(system) => system_nodes.push(BuildNode {
                id: system.id.clone(),
                label: system.id.clone(),
                kind: BuildNodeKind::System as i32,
                role: system.role.clone().unwrap_or_default(),
                detail: system.uses.render(),
            }),
            NodeKind::Resource(resource) => {
                if resource.written && !resource.read {
                    parallel_path_count += 1;
                }
                blueprint_nodes.push(BuildNode {
                    id: node.id.clone(),
                    label: resource.reference.name.clone(),
                    kind: BuildNodeKind::Blueprint as i32,
                    role: if resource.fact {
                        "fact".into()
                    } else {
                        "data".into()
                    },
                    detail: resource.reference.version.clone().unwrap_or_default(),
                });
            }
        }
    }
    blueprint_nodes.sort_by(|left, right| left.id.cmp(&right.id));
    let blueprint_count = blueprint_nodes.len() as u32;
    let mut nodes = system_nodes;
    nodes.extend(blueprint_nodes);

    let mut edges: Vec<BuildEdge> = graph
        .edges
        .iter()
        .map(|edge| BuildEdge {
            source_id: edge.source.clone(),
            target_id: edge.target.clone(),
        })
        .collect();
    edges.sort_by(|left, right| {
        (&left.source_id, &left.target_id).cmp(&(&right.source_id, &right.target_id))
    });
    edges.dedup_by(|left, right| {
        left.source_id == right.source_id && left.target_id == right.target_id
    });

    SystemGraph {
        world_id: world.id.clone(),
        world_label: label.into(),
        valid: true,
        nodes,
        edges,
        blueprint_count,
        parallel_path_count,
        diagnostics: vec![],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use valang::{CompileOptions, LanguageProfile};

    fn assemble_source(source: &str, world_id: &str) -> SystemGraph {
        let manifest =
            compile(source, CompileOptions::system(LanguageProfile::Valle)).expect("compiles");
        let world = manifest
            .worlds
            .iter()
            .find(|world| world.id == world_id)
            .expect("world exists");
        assemble(&manifest, world, "Test")
    }

    /// Regression (review finding): VAPI has always keyed blueprint nodes by
    /// the *rendered* reference and never consulted declared components, so
    /// a versioned reference onto a locally declared component must still
    /// surface as its own versioned node — even though Valled collapses it.
    #[test]
    fn blueprint_nodes_keep_rendered_versioned_ids_for_declared_components() {
        let graph = assemble_source(
            r#"
component raw {
 version: 1.0.0
 schema: "valle:raw@1"
}
system worker {
 version: 1.0.0
 uses: virgil:w@1.0.0
 reads: [raw]
 writes: [raw@1.0.0]
}
world demo {
 version: 1.0.0
 systems: [worker@1.0.0]
}
"#,
            "demo",
        );

        assert!(graph.valid, "{:?}", graph.diagnostics);
        let blueprints: Vec<(&str, &str)> = graph
            .nodes
            .iter()
            .filter(|node| node.kind == BuildNodeKind::Blueprint as i32)
            .map(|node| (node.id.as_str(), node.detail.as_str()))
            .collect();
        assert_eq!(blueprints, vec![("raw", ""), ("raw@1.0.0", "1.0.0")]);
        assert_eq!(graph.blueprint_count, 2);
        assert_eq!(graph.parallel_path_count, 1);

        let edges: Vec<(&str, &str)> = graph
            .edges
            .iter()
            .map(|edge| (edge.source_id.as_str(), edge.target_id.as_str()))
            .collect();
        assert_eq!(
            edges,
            vec![("raw", "worker"), ("worker", "raw@1.0.0")],
            "edges must reference the rendered ids too"
        );
        let node_ids: std::collections::BTreeSet<&str> =
            graph.nodes.iter().map(|node| node.id.as_str()).collect();
        for edge in &graph.edges {
            assert!(node_ids.contains(edge.source_id.as_str()));
            assert!(node_ids.contains(edge.target_id.as_str()));
        }
    }

    /// Regression (review finding): a resource whose id string equals a
    /// system's id appears as both node kinds — neither swallows the other.
    #[test]
    fn a_system_named_like_a_resource_yields_both_nodes() {
        let graph = assemble_source(
            r#"
                system widget {
                version: 1.0.0
                uses: virgil:w@1.0.0
                reads: [widget]
                writes: [out]
                }
                world demo {
                version: 1.0.0
                systems: [widget@1.0.0]
                }
                "#,
            "demo",
        );

        assert!(graph.valid, "{:?}", graph.diagnostics);
        assert_eq!(
            graph
                .nodes
                .iter()
                .filter(|node| node.id == "widget")
                .filter(|node| node.kind == BuildNodeKind::System as i32)
                .count(),
            1
        );
        assert_eq!(
            graph
                .nodes
                .iter()
                .filter(|node| node.id == "widget")
                .filter(|node| node.kind == BuildNodeKind::Blueprint as i32)
                .count(),
            1
        );
        assert_eq!(graph.blueprint_count, 2);
        assert!(
            graph
                .edges
                .iter()
                .any(|edge| edge.source_id == "widget" && edge.target_id == "widget"),
            "the self-referential read edge must survive"
        );
    }
}
