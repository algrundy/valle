//! Byte-for-byte regression guards for the `vspace` migration.
//!
//! The golden files under `tests/golden/` were captured from the original
//! hand-rolled graph walker in `services/build.rs` (pre-`vspace`). If the
//! shared derivation or this service's translation of it ever changes what
//! the builder canvas returns, these tests fail.

use vapi::{
    AppState,
    proto::{GetSystemGraphRequest, ListWorldsRequest, build_service_server::BuildService},
    services::BuildApi,
};

fn api() -> BuildApi {
    BuildApi(AppState::default())
}

#[tokio::test]
async fn sec_research_graph_matches_the_pre_vspace_golden() {
    let graph = api()
        .get_system_graph(tonic::Request::new(GetSystemGraphRequest {
            world_id: "sec-research".into(),
        }))
        .await
        .unwrap()
        .into_inner();
    let expected = include_str!("golden/sec-research.txt");
    assert_eq!(format!("{graph:?}"), expected.trim_end());
}

#[tokio::test]
async fn market_risk_graph_matches_the_pre_vspace_golden() {
    let graph = api()
        .get_system_graph(tonic::Request::new(GetSystemGraphRequest {
            world_id: "market-risk".into(),
        }))
        .await
        .unwrap()
        .into_inner();
    let expected = include_str!("golden/market-risk.txt");
    assert_eq!(format!("{graph:?}"), expected.trim_end());
}

#[tokio::test]
async fn world_summaries_match_the_pre_vspace_golden() {
    let worlds = api()
        .list_worlds(tonic::Request::new(ListWorldsRequest {
            space_id: String::new(),
        }))
        .await
        .unwrap()
        .into_inner();
    let expected = include_str!("golden/worlds.txt");
    assert_eq!(format!("{worlds:?}"), expected.trim_end());
}
