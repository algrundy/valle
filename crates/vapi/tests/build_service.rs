use vapi::{
    AppState,
    proto::{
        BuildNodeKind, GetSystemGraphRequest, ListWorldsRequest, ValidateSystemRequest,
        build_service_server::BuildService,
    },
    services::BuildApi,
};

fn api() -> BuildApi {
    BuildApi(AppState::default())
}

#[tokio::test]
async fn list_worlds_reports_every_fixture_as_valid() {
    let response = api()
        .list_worlds(tonic::Request::new(ListWorldsRequest {
            space_id: String::new(),
        }))
        .await
        .unwrap()
        .into_inner();
    assert_eq!(response.worlds.len(), 2);
    for world in &response.worlds {
        assert!(world.valid, "world `{}` failed to compile", world.id);
        assert!(world.system_count > 0);
        assert!(world.blueprint_count > 0);
    }
    assert!(
        response
            .worlds
            .iter()
            .any(|world| world.id == "sec-research")
    );
    assert!(
        response
            .worlds
            .iter()
            .any(|world| world.id == "market-risk")
    );
}

#[tokio::test]
async fn sec_research_graph_is_compiled_not_mocked() {
    let graph = api()
        .get_system_graph(tonic::Request::new(GetSystemGraphRequest {
            world_id: "sec-research".into(),
        }))
        .await
        .unwrap()
        .into_inner();

    assert!(graph.valid);
    assert_eq!(graph.world_label, "10-K intelligence");
    assert!(graph.diagnostics.is_empty());

    let system_nodes = graph
        .nodes
        .iter()
        .filter(|node| node.kind == BuildNodeKind::System as i32)
        .count();
    assert_eq!(system_nodes, 4, "expected all four newageb.val systems");

    // The three independent terminal outputs of the pipeline: the compiled
    // fact, the search index, and the raw fetch status — each written by a
    // system but never read back by another system in this world.
    assert_eq!(graph.parallel_path_count, 3);

    let blueprint_ids: Vec<&str> = graph
        .nodes
        .iter()
        .filter(|node| node.kind == BuildNodeKind::Blueprint as i32)
        .map(|node| node.id.as_str())
        .collect();
    assert!(blueprint_ids.contains(&"annual-revenue@1.0.0"));

    let annual_revenue = graph
        .nodes
        .iter()
        .find(|node| node.id == "annual-revenue@1.0.0")
        .unwrap();
    assert_eq!(annual_revenue.role, "fact");
    assert_eq!(annual_revenue.detail, "1.0.0");

    // Every edge must reference a node that actually exists on the canvas.
    let node_ids: std::collections::BTreeSet<&str> =
        graph.nodes.iter().map(|node| node.id.as_str()).collect();
    for edge in &graph.edges {
        assert!(node_ids.contains(edge.source_id.as_str()));
        assert!(node_ids.contains(edge.target_id.as_str()));
    }
}

#[tokio::test]
async fn unknown_world_is_not_found() {
    let error = api()
        .get_system_graph(tonic::Request::new(GetSystemGraphRequest {
            world_id: "does-not-exist".into(),
        }))
        .await
        .unwrap_err();
    assert_eq!(error.code(), tonic::Code::NotFound);
}

#[tokio::test]
async fn validate_system_returns_a_manifest_digest() {
    let validation = api()
        .validate_system(tonic::Request::new(ValidateSystemRequest {
            world_id: "market-risk".into(),
        }))
        .await
        .unwrap()
        .into_inner();
    assert!(validation.valid);
    assert!(validation.diagnostics.is_empty());
    assert!(validation.manifest_digest.starts_with("blake3:"));
}
