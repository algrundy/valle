use super::*;

#[tokio::test]
async fn page_search_boundary_preserves_replay_reopen_workspace_scope_artifact_ref_and_balance() {
    let dir = std::env::temp_dir().join(format!("vapi-vsearch-{}", Uuid::new_v4()));
    let api = ExecutionApi::default().with_page_index_path(dir.clone());
    let proto_artifact = TypedObjectReference {
        contract: DOCUMENT_TEXT.into(),
        object: Some(crate::proto::ImmutableObjectReference {
            store_id: "primary".into(),
            bucket: "valle-evidence".into(),
            object_key: "outputs/a1.json".into(),
            digest_algorithm: "blake3".into(),
            digest_hex: "8aefac82f4e462d899e46f1a424f3483e9664efb43a9bf8e33bbed00d6a7aace".into(),
            size_bytes: 512,
            media_type: "application/json".into(),
        }),
    };
    let document = ExtractedDocument {
        artifact: Some(proto_artifact.clone()),
        artifact_id: "document-text:test".into(),
        pages: vec![
            ExtractedPage {
                page: 1,
                start: 0,
                end: 12,
                evidence_ref: "ev:101040189:p1".into(),
                text: "Cover sheet\n".into(),
            },
            ExtractedPage {
                page: 2,
                start: 12,
                end: 72,
                evidence_ref: "ev:101040189:p2".into(),
                text: "Total political contributions maintained balance $569,675.55".into(),
            },
        ],
        ..Default::default()
    };
    let balance = PageBalance {
        cents: 56_967_555,
        period_end: "2026-02-21".into(),
        evidence_ref: "ev:101040189:p2".into(),
    };

    for _ in 0..2 {
        api.with_pages(|index| {
            index_pages(
                index,
                "ws-alpha",
                "texas-filing",
                "exec-1",
                "101040189",
                &document,
                Some(&balance),
            )
        })
        .unwrap();
    }
    drop(api);

    let reopened = ExecutionApi::default().with_page_index_path(dir.clone());
    let hits = reopened
        .search_pages(Request::new(SearchPagesRequest {
            space_id: "ws-alpha".into(),
            filing_id: "101040189".into(),
            query: "contributions balance".into(),
            limit: 10,
        }))
        .await
        .unwrap()
        .into_inner()
        .hits;
    assert_eq!(hits.len(), 1);
    let hit = &hits[0];
    assert_eq!(hit.page, 2);
    assert_eq!(hit.evidence_ref, "ev:101040189:p2");
    assert_eq!((hit.start, hit.end), (12, 72));
    assert_eq!(
        hit.artifact_digest.as_deref(),
        Some("blake3:8aefac82f4e462d899e46f1a424f3483e9664efb43a9bf8e33bbed00d6a7aace")
    );
    assert_eq!(
        hit.contribution_balance,
        Some(crate::proto::PageBalance {
            cents: 56_967_555,
            period_end: "2026-02-21".into(),
            evidence_ref: "ev:101040189:p2".into(),
        })
    );
    let stored_ref = reopened
        .with_pages(|index| index.artifact_ref("ws-alpha", "101040189", &hit.artifact_id))
        .unwrap()
        .unwrap();
    assert_eq!(
        TypedObjectReference::decode(stored_ref.as_slice()).unwrap(),
        proto_artifact
    );

    let empty_hits = reopened
        .search_pages(Request::new(SearchPagesRequest {
            space_id: "ws-empty".into(),
            filing_id: "101040189".into(),
            query: "contributions balance".into(),
            limit: 10,
        }))
        .await
        .unwrap()
        .into_inner()
        .hits;
    assert!(empty_hits.is_empty());

    drop(reopened);
    std::fs::remove_dir_all(dir).unwrap();
}

const WORKSPACE: &str = "workspace-texas-proof";
const EMPTY_WORKSPACE: &str = "workspace-empty";
const FILINGS: [&str; 2] = ["101035303", "101040189"];
const QUERY: &str = "contribution balance";

/// Real Vextract artifacts, named `<filing_id>.text.json`. The directory is
/// machine-specific, so it comes from the environment:
/// `VALLE_PAGE_SEARCH_ARTIFACTS=<dir> cargo test -p vapi page_search -- --ignored`
fn load(filing_id: &str) -> ExtractedDocument {
    let dir = std::env::var("VALLE_PAGE_SEARCH_ARTIFACTS")
        .expect("set VALLE_PAGE_SEARCH_ARTIFACTS to the directory of <filing>.text.json artifacts");
    let bytes = std::fs::read(format!("{dir}/{filing_id}.text.json")).expect("artifact readable");
    let mut document = extracted_document(&bytes).expect("valid document-text-v1");
    // Stands in for the reference `read_verified` checked these bytes against.
    document.artifact = Some(TypedObjectReference {
        contract: "document-text-v1".into(),
        object: Some(crate::proto::ImmutableObjectReference {
            digest_algorithm: "blake3".into(),
            digest_hex: blake3::hash(&bytes).to_hex().to_string(),
            size_bytes: bytes.len() as u64,
            media_type: "application/json".into(),
            ..Default::default()
        }),
    });
    document
}

fn search_all(index: &PageIndex, workspace: &str) -> Vec<Vec<vsearch::PageHit>> {
    FILINGS
        .iter()
        .map(|filing| index.search(workspace, filing, QUERY, None, 10).unwrap())
        .collect()
}

#[test]
#[ignore = "needs real Vextract artifacts via VALLE_PAGE_SEARCH_ARTIFACTS"]
fn real_texas_filings_hit_page_two_and_stay_scoped() {
    let documents: Vec<_> = FILINGS
        .iter()
        .map(|filing| (*filing, load(filing)))
        .collect();
    let mut index = PageIndex::open(None).unwrap();
    let mut indexed = 0;
    for (filing_id, document) in &documents {
        indexed += index_pages(
            &mut index,
            WORKSPACE,
            "texas-filing",
            "run",
            filing_id,
            document,
            None,
        )
        .unwrap();
    }
    assert_eq!(indexed, 9 + 18, "one entry per extracted page");

    let first = search_all(&index, WORKSPACE);
    for ((filing_id, document), hits) in documents.iter().zip(&first) {
        let hit = hits.iter().find(|hit| hit.page == 2).expect("page-2 hit");
        let page = &document.pages[1];
        assert_eq!(hit.workspace_id, WORKSPACE);
        assert_eq!(hit.filing_id, *filing_id);
        assert_eq!(hit.artifact_id, document.artifact_id);
        assert_eq!(hit.evidence_ref, page.evidence_ref);
        assert_eq!((hit.start, hit.end), (page.start, page.end));
        let reference = document.artifact.as_ref().unwrap().object.as_ref().unwrap();
        assert_eq!(
            hit.artifact_digest.as_deref(),
            Some(&*format!("blake3:{}", reference.digest_hex))
        );
        let text = page.text.to_lowercase();
        assert!(text.contains("contribution") && text.contains("balance"));
        // Both terms occur on the page. A bounded snippet may show only one.
        let snippet = hit.snippet.to_lowercase();
        assert!(
            snippet.contains("contribution") || snippet.contains("balance"),
            "{}",
            hit.snippet
        );
        assert!(
            hits.iter().all(|hit| hit.filing_id == *filing_id),
            "no cross-filing hits"
        );
    }
    println!("observed hits: {first:#?}");

    // The stacked "CONTRIBUTION / BALANCE" form label is not adjacent in
    // reading order, so a strict phrase query finds nothing.
    for filing_id in FILINGS {
        assert!(
            index
                .search(WORKSPACE, filing_id, "\"contribution balance\"", None, 10)
                .unwrap()
                .is_empty()
        );
    }

    for (filing_id, document) in &documents {
        index_pages(
            &mut index,
            WORKSPACE,
            "texas-filing",
            "run",
            filing_id,
            document,
            None,
        )
        .unwrap();
    }
    assert_eq!(
        search_all(&index, WORKSPACE),
        first,
        "reindex keeps hit identities and counts"
    );

    assert!(
        search_all(&index, EMPTY_WORKSPACE)
            .iter()
            .all(Vec::is_empty)
    );
}
