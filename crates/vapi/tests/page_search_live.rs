//! Live proof: index real Vextract outputs through the ordinary result read,
//! find them with `SearchPages`, reopen them with `ReadPage`, and show that
//! another workspace can neither find nor read them.
//!
//! Needs the dev stack (Postgres, NATS, MinIO) and Vapi's environment:
//! `set -a; . .local-k3s/composer/vapi.env; set +a;
//!  cargo test -p vapi --test page_search_live -- --ignored --nocapture`

use std::sync::Arc;

use tonic::{Code, Request};
use vapi::{
    proto::{
        GetExecutionResultRequest, IndexExecutionResultRequest, ListPageSearchesRequest,
        ReadPageRequest, RunSavedSearchRequest, SavePageSearchRequest, SearchPagesRequest,
        execution_service_server::ExecutionService,
    },
    services::{ExecutionApi, MinioBuckets},
};

struct Run {
    filing_id: &'static str,
    space_id: &'static str,
    world_id: &'static str,
    deployment_id: &'static str,
    job_id: &'static str,
    artifact_blake3: &'static str,
}

/// The Texas design and holdout runs recorded under `.local-k3s/texas-filing/`.
const RUNS: [Run; 2] = [
    Run {
        filing_id: "101040189",
        space_id: "investigation-16dce18d-2908-4458-9d3d-52b994226d0f",
        world_id: "ch-robinson-intake-28e50d88bda7",
        deployment_id: "01a1cd86-b3a2-7871-b643-3df5cc67e4e4",
        job_id: "01a1cd86-dcc7-7320-b5f6-43756307d964",
        artifact_blake3: "8aefac82f4e462d899e46f1a424f3483e9664efb43a9bf8e33bbed00d6a7aace",
    },
    Run {
        filing_id: "101035303",
        space_id: "texas-holdout-204943",
        world_id: "texas-filing-574686dd098c",
        deployment_id: "01a1cda9-409f-75f0-8c81-eecdb51c27d4",
        job_id: "01a1cda9-8ef3-7c90-a61b-e895ffd79fda",
        artifact_blake3: "7670bc6bf708080607f639f35f590a20508a73ae3b13e5a1c2c8bfc6741a5665",
    },
];
const QUERY: &str = "contribution balance";
const EMPTY_SPACE: &str = "page-search-empty-workspace";
const SAVED_SEARCHES: &str = include_str!("../../valang/examples/texas-page-search.val");

async fn saved(
    api: &ExecutionApi,
    space_id: &str,
    filing_id: &str,
) -> vapi::proto::RunSavedSearchResponse {
    api.run_saved_search(Request::new(RunSavedSearchRequest {
        space_id: space_id.into(),
        source: SAVED_SEARCHES.replace(
            "world: texas-filing",
            &format!(
                "world: {}",
                RUNS.iter()
                    .find(|run| run.filing_id == filing_id)
                    .unwrap()
                    .world_id
            ),
        ),
        search_id: format!("tec-balance-{filing_id}"),
    }))
    .await
    .unwrap()
    .into_inner()
}

fn api() -> ExecutionApi {
    let url = std::env::var("VAPI_DATABASE_URL").expect("source .local-k3s/composer/vapi.env");
    let pool = sqlx::postgres::PgPoolOptions::new()
        .max_connections(2)
        .connect_lazy(&url)
        .unwrap();
    let objects = MinioBuckets::from_env().expect("MINIO_* from vapi.env");
    ExecutionApi::default()
        .with_pool(pool)
        .with_objects(Arc::new(objects))
}

fn search(space_id: &str, filing_id: &str) -> Request<SearchPagesRequest> {
    Request::new(SearchPagesRequest {
        space_id: space_id.into(),
        filing_id: filing_id.into(),
        query: QUERY.into(),
        limit: 0,
    })
}

#[tokio::test]
#[ignore = "needs the live valle-dev stack and vapi.env"]
async fn real_outputs_are_found_reopened_and_workspace_scoped() {
    let path = std::env::temp_dir().join(format!("valle-page-search-{}", uuid::Uuid::new_v4()));
    let api = api().with_page_index_path(path.clone());
    for run in &RUNS {
        let receipt = GetExecutionResultRequest {
            space_id: run.space_id.into(),
            world_id: run.world_id.into(),
            deployment_id: run.deployment_id.into(),
            job_id: run.job_id.into(),
        };
        let indexed = api
            .get_execution_result(Request::new(receipt.clone()))
            .await
            .unwrap()
            .into_inner();
        assert_eq!(indexed.filing_id, run.filing_id);
        assert_eq!(
            indexed
                .document
                .unwrap()
                .artifact
                .unwrap()
                .object
                .unwrap()
                .digest_hex,
            run.artifact_blake3
        );

        let wrong_filing = api
            .index_execution_result(Request::new(IndexExecutionResultRequest {
                result: Some(receipt.clone()),
                filing_id: "123456789".into(),
            }))
            .await
            .unwrap_err();
        assert_eq!(wrong_filing.code(), Code::InvalidArgument);
        assert!(
            api.search_pages(search(run.space_id, "123456789"))
                .await
                .unwrap()
                .into_inner()
                .hits
                .is_empty()
        );

        // The receipt itself is workspace-bound: another space cannot index it.
        let foreign = api
            .index_execution_result(Request::new(IndexExecutionResultRequest {
                result: Some(GetExecutionResultRequest {
                    space_id: EMPTY_SPACE.into(),
                    ..receipt
                }),
                filing_id: run.filing_id.into(),
            }))
            .await
            .unwrap_err();
        assert_ne!(foreign.code(), Code::Ok);
    }

    for run in &RUNS {
        let hits = api
            .search_pages(search(run.space_id, run.filing_id))
            .await
            .unwrap()
            .into_inner()
            .hits;
        assert_eq!(hits.len(), 1, "{hits:?}");
        let hit = &hits[0];
        assert_eq!(
            (hit.page, hit.filing_id.as_str(), hit.workspace_id.as_str()),
            (2, run.filing_id, run.space_id)
        );
        assert_eq!(
            hit.artifact_digest.as_deref(),
            Some(&*format!("blake3:{}", run.artifact_blake3))
        );
        let (expected_date, expected_cents) = match run.filing_id {
            "101040189" => ("2026-02-21", 56967555),
            "101035303" => ("2026-01-22", 61226831),
            _ => unreachable!(),
        };
        let balance = hit.contribution_balance.as_ref().expect("typed balance");
        assert_eq!(
            (balance.period_end.as_str(), balance.cents),
            (expected_date, expected_cents)
        );
        assert_eq!(balance.evidence_ref, hit.evidence_ref);

        let opened = api
            .read_page(Request::new(ReadPageRequest {
                space_id: run.space_id.into(),
                filing_id: hit.filing_id.clone(),
                artifact_id: hit.artifact_id.clone(),
                page: hit.page,
            }))
            .await
            .unwrap()
            .into_inner();
        let page = opened.page.unwrap();
        assert_eq!(opened.artifact_id, hit.artifact_id);
        assert_eq!(
            (page.page, &page.evidence_ref, page.start, page.end),
            (2, &hit.evidence_ref, hit.start, hit.end)
        );
        assert!(page.text.contains("CONTRIBUTION") && page.text.contains("BALANCE"));
        let digest = opened.artifact.unwrap().object.unwrap().digest_hex;
        assert_eq!(digest, run.artifact_blake3);
        println!(
            "opened page {} of {} ({} chars), {}",
            page.page,
            opened.page_count,
            page.text.chars().count(),
            page.evidence_ref
        );

        // Neither the other filing's workspace nor an empty one sees this hit.
        for other in [
            RUNS.iter()
                .find(|r| r.space_id != run.space_id)
                .unwrap()
                .space_id,
            EMPTY_SPACE,
        ] {
            assert!(
                api.search_pages(search(other, run.filing_id))
                    .await
                    .unwrap()
                    .into_inner()
                    .hits
                    .is_empty()
            );
            let denied = api
                .read_page(Request::new(ReadPageRequest {
                    space_id: other.into(),
                    filing_id: hit.filing_id.clone(),
                    artifact_id: hit.artifact_id.clone(),
                    page: hit.page,
                }))
                .await
                .unwrap_err();
            assert_eq!(denied.code(), Code::NotFound);
        }
    }

    // Re-indexing through the same entry point replaces, never duplicates.
    let before: Vec<_> = all_hits(&api).await;
    for run in &RUNS {
        api.index_execution_result(Request::new(IndexExecutionResultRequest {
            result: Some(GetExecutionResultRequest {
                space_id: run.space_id.into(),
                world_id: run.world_id.into(),
                deployment_id: run.deployment_id.into(),
                job_id: run.job_id.into(),
            }),
            filing_id: run.filing_id.into(),
        }))
        .await
        .unwrap();
    }
    assert_eq!(all_hits(&api).await, before);

    for (run, direct) in RUNS.iter().zip(&before) {
        let first = saved(&api, run.space_id, run.filing_id).await;
        assert_eq!(&first.hits, direct);
        assert!(first.search_digest.starts_with("blake3:"));
        assert!(
            saved(&api, EMPTY_SPACE, run.filing_id)
                .await
                .hits
                .is_empty()
        );
        let source =
            SAVED_SEARCHES.replace("world: texas-filing", &format!("world: {}", run.world_id));
        let wrong_world = api
            .run_saved_search(Request::new(RunSavedSearchRequest {
                space_id: run.space_id.into(),
                source: SAVED_SEARCHES.into(),
                search_id: first.search_id.clone(),
            }))
            .await
            .unwrap()
            .into_inner();
        assert!(wrong_world.hits.is_empty());
        api.save_page_search(Request::new(SavePageSearchRequest {
            space_id: run.space_id.into(),
            source,
            search_id: first.search_id,
        }))
        .await
        .unwrap();
    }

    drop(api);
    let reopened = self::api().with_page_index_path(path.clone());
    assert_eq!(all_hits(&reopened).await, before);
    for (run, direct) in RUNS.iter().zip(&before) {
        let id = format!("tec-balance-{}", run.filing_id);
        let list = reopened
            .list_page_searches(Request::new(ListPageSearchesRequest {
                space_id: run.space_id.into(),
            }))
            .await
            .unwrap()
            .into_inner()
            .searches;
        assert_eq!(
            list.iter().map(|item| &item.search_id).collect::<Vec<_>>(),
            [&id]
        );
        let request = RunSavedSearchRequest {
            space_id: run.space_id.into(),
            search_id: id,
            source: String::new(),
        };
        let stored = reopened
            .run_saved_search(Request::new(request.clone()))
            .await
            .unwrap()
            .into_inner();
        assert_eq!(&stored.hits, direct);
        let missing = reopened
            .run_saved_search(Request::new(RunSavedSearchRequest {
                space_id: EMPTY_SPACE.into(),
                ..request
            }))
            .await
            .unwrap_err();
        assert_eq!(missing.code(), Code::NotFound);
    }
    drop(reopened);
    std::fs::remove_dir_all(path).unwrap();
}

async fn all_hits(api: &ExecutionApi) -> Vec<Vec<vapi::proto::PageHit>> {
    let mut all = Vec::new();
    for run in &RUNS {
        all.push(
            api.search_pages(search(run.space_id, run.filing_id))
                .await
                .unwrap()
                .into_inner()
                .hits,
        );
    }
    all
}
