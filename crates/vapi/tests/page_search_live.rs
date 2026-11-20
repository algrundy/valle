//! Exercises the indexing consumer with two requests from a live Texas run.
//! Set VALLE_PAGE_INDEX_REQUESTS to the JSON Lines payloads from Vroster's
//! published page-index outbox while the deployments are still active. Source
//! .local-k3s/composer/vapi.env for database and object storage access.

use std::{path::Path, sync::Arc};

use tonic::{Code, Request};
use valle_core::workflow::{PageIndexRequest, page_index_subject};
use vapi::{
    proto::{
        PageHit, ReadPageRequest, RunSavedSearchRequest, SavePageSearchRequest, SearchPagesRequest,
        execution_service_server::ExecutionService,
    },
    services::{
        ExecutionApi, MinioBuckets,
        page_index::{Outcome, handle},
    },
};

const EMPTY_SPACE: &str = "page-search-empty-workspace";

fn api(path: &Path) -> ExecutionApi {
    let url = std::env::var("VAPI_DATABASE_URL").expect("source vapi.env");
    let pool = sqlx::postgres::PgPoolOptions::new()
        .max_connections(2)
        .connect_lazy(&url)
        .unwrap();
    let objects = MinioBuckets::from_env().expect("MinIO settings from vapi.env");
    ExecutionApi::default()
        .with_pool(pool)
        .with_objects(Arc::new(objects))
        .with_page_index_path(path.to_path_buf())
}

async fn search(api: &ExecutionApi, space: &str, filing: &str) -> Vec<PageHit> {
    api.search_pages(Request::new(SearchPagesRequest {
        space_id: space.into(),
        filing_id: filing.into(),
        query: "contribution balance".into(),
        limit: 10,
    }))
    .await
    .unwrap()
    .into_inner()
    .hits
}

async fn consume(api: &ExecutionApi, request: &PageIndexRequest) -> Outcome {
    handle(
        api,
        &page_index_subject(&request.deployment_id),
        &serde_json::to_vec(request).unwrap(),
    )
    .await
}

#[tokio::test]
#[ignore = "needs live opted-in Texas deployments and their published requests"]
async fn queued_outputs_are_replay_safe_scoped_and_reopenable() {
    let request_file =
        std::env::var("VALLE_PAGE_INDEX_REQUESTS").expect("set VALLE_PAGE_INDEX_REQUESTS");
    let input = std::fs::read_to_string(request_file).unwrap();
    let requests: Vec<PageIndexRequest> = input
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(
        requests.len(),
        2,
        "capture two requests for distinct filings"
    );

    let path = std::env::temp_dir().join(format!("valle-page-search-{}", uuid::Uuid::new_v4()));
    let live = api(&path);

    // The objects each pass storage digest verification. The consumer must
    // still reject a capture from the wrong extraction.
    let mut mismatched = requests[0].clone();
    mismatched.capture = requests[1].capture.clone();
    let rejected = consume(&live, &mismatched).await;
    assert!(
        matches!(&rejected, Outcome::Rejected(reason) if reason.contains("does not match")),
        "{rejected:?}"
    );

    let mut verified = Vec::new();
    for request in &requests {
        let outcome = consume(&live, request).await;
        let Outcome::Indexed(indexed) = &outcome else {
            panic!("expected an index commit: {outcome:?}")
        };
        let (space, filing) = (&indexed.workspace_id, &indexed.filing_id);
        let hits = search(&live, space, filing).await;
        assert_eq!(hits.len(), 1);
        let hit = &hits[0];
        let (date, cents, source_sha) = match filing.as_str() {
            "101040189" => (
                "2026-02-21",
                56_967_555,
                "d49d14f55fdc826461c0fc62cf0af21520dec49393425854906943d6f63458b3",
            ),
            "101035303" => (
                "2026-01-22",
                61_226_831,
                "17bd068282b18e444b99feb04a6bf9bc2f2e2107aef35f98ed45384e0aebe979",
            ),
            other => panic!("unexpected filing {other}"),
        };
        assert_eq!(hit.page, 2);
        assert_eq!(hit.evidence_ref, format!("pdf:sha256:{source_sha}#page=2"));
        assert_eq!(
            hit.artifact_digest.as_deref(),
            Some(format!("blake3:{}", request.artifact.object.digest().hex()).as_str())
        );
        let balance = hit.contribution_balance.as_ref().unwrap();
        assert_eq!((balance.period_end.as_str(), balance.cents), (date, cents));
        assert_eq!(balance.evidence_ref, hit.evidence_ref);

        let page = ReadPageRequest {
            space_id: space.clone(),
            filing_id: filing.clone(),
            artifact_id: hit.artifact_id.clone(),
            page: hit.page,
        };
        let opened = live
            .read_page(Request::new(page.clone()))
            .await
            .unwrap()
            .into_inner()
            .page
            .unwrap();
        assert_eq!(
            (opened.evidence_ref.as_str(), opened.start, opened.end),
            (hit.evidence_ref.as_str(), hit.start, hit.end)
        );
        assert!(opened.text.contains("CONTRIBUTION") && opened.text.contains("BALANCE"));
        assert!(search(&live, EMPTY_SPACE, filing).await.is_empty());
        assert_eq!(
            live.read_page(Request::new(ReadPageRequest {
                space_id: EMPTY_SPACE.into(),
                ..page
            }))
            .await
            .unwrap_err()
            .code(),
            Code::NotFound
        );

        assert_eq!(consume(&live, request).await, outcome);
        assert_eq!(search(&live, space, filing).await, hits);
        let id = format!("tec-balance-{filing}");
        let source = format!(
            "search {id} {{\nworld: {}\nindex: extracted-pages\ntext: \"contribution balance\"\nfilters: [filing-id|eq|{filing}]\nselect: [filing-id, page, evidence-ref, snippet]\nlimit: 5\n}}",
            request.world_id,
        );
        let wrong_world = live
            .run_saved_search(Request::new(RunSavedSearchRequest {
                space_id: space.clone(),
                source: source.replace(
                    &format!("world: {}", request.world_id),
                    "world: unrelated-world",
                ),
                search_id: id.clone(),
            }))
            .await
            .unwrap()
            .into_inner();
        assert!(wrong_world.hits.is_empty());
        live.save_page_search(Request::new(SavePageSearchRequest {
            space_id: space.clone(),
            source,
            search_id: id.clone(),
        }))
        .await
        .unwrap();
        verified.push((space.clone(), filing.clone(), id, hits));
    }
    assert_ne!(verified[0].1, verified[1].1);

    drop(live);
    let reopened = api(&path);
    for (space, filing, id, before) in verified {
        assert_eq!(search(&reopened, &space, &filing).await, before);
        let stored = RunSavedSearchRequest {
            space_id: space,
            search_id: id,
            source: String::new(),
        };
        assert_eq!(
            reopened
                .run_saved_search(Request::new(stored.clone()))
                .await
                .unwrap()
                .into_inner()
                .hits,
            before
        );
        assert_eq!(
            reopened
                .run_saved_search(Request::new(RunSavedSearchRequest {
                    space_id: EMPTY_SPACE.into(),
                    ..stored
                }))
                .await
                .unwrap_err()
                .code(),
            Code::NotFound
        );
    }
    drop(reopened);
    std::fs::remove_dir_all(path).unwrap();
}
