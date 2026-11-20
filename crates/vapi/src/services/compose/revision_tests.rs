//! Saved revisions through the public API: what a save keeps, what it
//! refuses, and that deployment only ever sees a stored snapshot.
use std::sync::Arc;

use tonic::{Code, Request};

use super::{
    ComposerApi,
    lower::lower,
    manifest::resolve,
    submission_tests::{TestInbox, saved_request},
    tests::complete_composition,
};
use crate::{
    AppState,
    proto::{
        CanvasLayout, CommitCompositionRequest, CommitIntent, Composition, CompositionDocument,
        LoadCompositionRequest, SaveCompositionRequest, SaveCompositionResponse, SymbolPlacement,
        composer_service_server::ComposerService,
    },
};

pub(super) fn layout(x: f64) -> CanvasLayout {
    CanvasLayout {
        placements: vec![
            SymbolPlacement {
                symbol_id: "sym_a".into(),
                x,
                y: 40.0,
                pinned: true,
            },
            SymbolPlacement {
                symbol_id: "sym_b".into(),
                x: x + 200.0,
                y: 40.0,
                pinned: false,
            },
        ],
        branches_reversed: false,
    }
}

pub(super) async fn save(
    api: &ComposerApi,
    composition: &Composition,
    layout: CanvasLayout,
    base_revision: u64,
) -> SaveCompositionResponse {
    api.save_composition(Request::new(SaveCompositionRequest {
        composition: Some(composition.clone()),
        layout: Some(layout),
        base_revision,
    }))
    .await
    .expect("save is answered")
    .into_inner()
}

pub(super) async fn load(api: &ComposerApi, revision: u64) -> CompositionDocument {
    api.load_composition(Request::new(LoadCompositionRequest {
        space_id: "sec-research".into(),
        composition_id: "ten-k".into(),
        revision,
    }))
    .await
    .expect("composition loads")
    .into_inner()
}

pub(super) fn deploy(revision: u64, digest: &str, key: &str) -> CommitCompositionRequest {
    CommitCompositionRequest {
        composition: None,
        intent: CommitIntent::Deploy as i32,
        request_key: key.into(),
        expected_composition_digest: digest.into(),
        space_id: "sec-research".into(),
        composition_id: "ten-k".into(),
        revision,
    }
}

#[tokio::test]
async fn a_pasted_source_url_reopens_with_the_draft_and_stays_out_of_deployments() {
    let api = ComposerApi::new(AppState::default());
    let original = complete_composition();
    let mut edited = original.clone();
    edited.symbols[0].source_url = Some("https://example.org/files/report.zip".into());

    let saved = save(&api, &edited, layout(10.0), 0).await;
    assert_eq!(saved.revision, 1);
    let reopened = load(&api, 0).await.composition.unwrap();
    assert_eq!(reopened, edited);

    let base = lower(&original).unwrap();
    let with_url = lower(&reopened).unwrap();
    assert_eq!(base.source, with_url.source);
}

#[tokio::test]
async fn a_save_reopens_with_its_layout_and_moving_a_node_changes_no_digest() {
    let api = ComposerApi::new(AppState::default());
    let composition = complete_composition();

    let first = save(&api, &composition, layout(10.0), 0).await;
    assert!(!first.conflict);
    assert_eq!(first.revision, 1);

    let opened = load(&api, 0).await;
    assert_eq!(opened.revision, 1);
    assert_eq!(opened.composition.as_ref(), Some(&composition));
    assert_eq!(opened.layout, Some(layout(10.0)));
    assert_eq!(opened.content_digest, first.content_digest);

    // Dragging a ring is a new revision with the same meaning.
    let moved = save(&api, &composition, layout(300.0), 1).await;
    assert_eq!(moved.revision, 2);
    assert_eq!(moved.content_digest, first.content_digest);
    let reopened = load(&api, 0).await;
    assert_eq!(reopened.layout, Some(layout(300.0)));
    assert_eq!(
        resolve(reopened.composition.as_ref().unwrap()).composition_digest,
        resolve(&composition).composition_digest
    );

    // Earlier revisions stay readable exactly as written.
    let original = load(&api, 1).await;
    assert_eq!(original.layout, Some(layout(10.0)));
    assert_eq!(original.latest_revision, 2);

    // Saving what is already stored writes nothing.
    assert_eq!(save(&api, &composition, layout(300.0), 2).await.revision, 2);
}

#[tokio::test]
async fn two_editors_from_one_revision_cannot_overwrite_each_other() {
    let api = ComposerApi::new(AppState::default());
    let composition = complete_composition();
    save(&api, &composition, layout(10.0), 0).await;

    let mut alice = composition.clone();
    alice.title = "Alice's 10-K".into();
    let mut bob = composition.clone();
    bob.title = "Bob's 10-K".into();

    assert_eq!(save(&api, &alice, layout(10.0), 1).await.revision, 2);
    let refused = save(&api, &bob, layout(10.0), 1).await;
    assert!(refused.conflict);
    assert_eq!(refused.revision, 2);
    let current = refused.current.expect("the conflict carries the winner");
    assert_eq!(current.composition.unwrap().title, "Alice's 10-K");
    assert_eq!(
        load(&api, 0).await.composition.unwrap().title,
        "Alice's 10-K"
    );

    // "Create" cannot replace an existing draft either.
    assert!(save(&api, &bob, layout(10.0), 0).await.conflict);
    // Nor can a client that remembers a revision that never existed.
    let mut stranger = composition.clone();
    stranger.composition_id = "never-saved".into();
    let refused = save(&api, &stranger, layout(10.0), 4).await;
    assert!(refused.conflict && refused.current.is_none());
}

#[tokio::test]
async fn deployment_needs_a_saved_revision_and_refuses_a_different_drawing() {
    let inbox = Arc::new(TestInbox::default());
    let api = ComposerApi::new(AppState::default()).with_inbox(inbox.clone());
    let composition = complete_composition();
    let digest = resolve(&composition).composition_digest;

    let unsaved = api
        .commit_composition(Request::new(CommitCompositionRequest {
            composition: Some(composition.clone()),
            ..deploy(0, &digest, "unsaved")
        }))
        .await
        .unwrap_err();
    assert_eq!(unsaved.code(), Code::FailedPrecondition);
    let missing = api
        .commit_composition(Request::new(deploy(1, &digest, "missing")))
        .await
        .unwrap_err();
    assert_eq!(missing.code(), Code::NotFound);

    save(&api, &composition, layout(10.0), 0).await;
    let mut edited = composition.clone();
    edited.symbols[1].label = "Extract something else".into();
    let refused = api
        .commit_composition(Request::new(CommitCompositionRequest {
            composition: Some(edited),
            ..deploy(1, &digest, "edited")
        }))
        .await
        .unwrap()
        .into_inner();
    assert!(!refused.accepted);
    assert!(
        refused
            .plan
            .unwrap()
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == "unsaved_changes")
    );
    assert!(inbox.rows.lock().unwrap().is_empty());
}

#[tokio::test]
async fn editing_after_deploy_leaves_the_deployed_snapshot_unchanged() {
    let inbox = Arc::new(TestInbox::default());
    let api = ComposerApi::new(AppState::default()).with_inbox(inbox.clone());
    let composition = complete_composition();
    let request = saved_request(&api, composition.clone()).await;
    let receipt = api
        .commit_composition(Request::new(request))
        .await
        .unwrap()
        .into_inner();
    assert!(receipt.accepted);

    // The draft moves on; the submission does not.
    let mut edited = composition.clone();
    edited.symbols[1].label = "Extract 10-Q".into();
    let next = save(&api, &edited, layout(10.0), 1).await;
    assert_eq!(next.revision, 2);
    assert_ne!(
        next.content_digest,
        receipt.source.as_ref().unwrap().content_digest
    );

    let rows = inbox.rows.lock().unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].source, lower(&composition).unwrap().source);
    drop(rows);
    let opened = load(&api, 0).await;
    assert_eq!(opened.revision, 2);
    assert_eq!(opened.deployed_revision, 1);
    assert_eq!(
        opened.deployed_composition_digest,
        resolve(&composition).composition_digest
    );
    assert_ne!(
        resolve(opened.composition.as_ref().unwrap()).composition_digest,
        opened.deployed_composition_digest
    );
}

#[tokio::test]
async fn retrying_deploy_after_only_moving_nodes_replays_the_original_revision() {
    let inbox = Arc::new(TestInbox::default());
    let api = ComposerApi::new(AppState::default()).with_inbox(inbox.clone());
    let composition = complete_composition();
    let digest = resolve(&composition).composition_digest;
    save(&api, &composition, layout(10.0), 0).await;
    let first = api
        .commit_composition(Request::new(deploy(1, &digest, "press-1")))
        .await
        .unwrap()
        .into_inner();

    save(&api, &composition, layout(500.0), 1).await;
    let retry = api
        .commit_composition(Request::new(deploy(2, &digest, "press-1")))
        .await
        .unwrap()
        .into_inner();
    assert!(retry.replayed);
    assert_eq!(retry.submission_id, first.submission_id);
    // What is deploying is revision 1, and the receipt says so.
    assert_eq!(retry.source.unwrap().revision, 1);
    assert_eq!(inbox.rows.lock().unwrap().len(), 1);
}
