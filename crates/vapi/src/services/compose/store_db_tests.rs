//! Opt-in PostgreSQL proof of durable drafts and revision identity. Each test
//! gets an isolated SQLx database with Valled's migrations applied:
//!
//!   DATABASE_URL=postgres://... cargo test -p vapi --lib -- --ignored store_db
use std::sync::Arc;

use sqlx::{PgPool, Row};
use tonic::Request;
use valled::data::pgsql::postgres::PostgresRepository;

use super::{
    ComposerApi,
    lower::lower,
    manifest::resolve,
    revision_tests::{deploy, layout, load, save},
    store::{CompositionStore, PgCompositionStore, SaveResult},
    tests::complete_composition,
};
use crate::{
    AppState,
    proto::{GetCompositionSubmissionRequest, composer_service_server::ComposerService},
};

fn api(pool: &PgPool) -> ComposerApi {
    ComposerApi::new(AppState::default())
        .with_store(Arc::new(PgCompositionStore::new(pool.clone())))
        .with_inbox(Arc::new(PostgresRepository::new(pool.clone())))
}

#[sqlx::test(migrations = "../valled/migrations")]
#[ignore = "requires DATABASE_URL with permission to create an isolated test database"]
async fn store_db_a_restarted_vapi_reopens_the_same_revision_and_layout(pool: PgPool) {
    let composition = complete_composition();
    let before = api(&pool);
    assert_eq!(
        save(&before, &composition, layout(10.0), 0).await.revision,
        1
    );
    let moved = save(&before, &composition, layout(300.0), 1).await;
    assert_eq!(moved.revision, 2);
    drop(before);

    // A fresh service over the same database is a Vapi restart.
    let after = api(&pool);
    let reopened = load(&after, 0).await;
    assert_eq!(reopened.revision, 2);
    assert_eq!(reopened.latest_revision, 2);
    assert_eq!(reopened.composition.as_ref(), Some(&composition));
    assert_eq!(reopened.layout, Some(layout(300.0)));
    assert_eq!(reopened.content_digest, moved.content_digest);
    assert_eq!(load(&after, 1).await.layout, Some(layout(10.0)));
    // Layout is outside the content digest, so both revisions share it.
    assert_eq!(load(&after, 1).await.content_digest, moved.content_digest);
}

#[sqlx::test(migrations = "../valled/migrations")]
#[ignore = "requires DATABASE_URL with permission to create an isolated test database"]
async fn store_db_concurrent_editors_produce_exactly_one_winner(pool: PgPool) {
    let store = Arc::new(PgCompositionStore::new(pool.clone()));
    let composition = complete_composition();

    // Racing creators: one draft, one revision 1.
    let creators = (0..8).map(|index| {
        let store = store.clone();
        let mut draft = composition.clone();
        draft.title = format!("creator {index}");
        tokio::spawn(async move { store.save(&draft, &layout(0.0), 0).await.unwrap() })
    });
    let created = futures_saved(creators).await;
    assert_eq!(created, 1, "exactly one creator wins");

    // Racing editors of revision 1: one revision 2, the rest conflict.
    let editors = (0..8).map(|index| {
        let store = store.clone();
        let mut draft = composition.clone();
        draft.title = format!("editor {index}");
        tokio::spawn(async move { store.save(&draft, &layout(0.0), 1).await.unwrap() })
    });
    assert_eq!(futures_saved(editors).await, 1, "exactly one editor wins");

    let head = store
        .load("sec-research", "ten-k", None)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(head.revision, 2);
    assert!(head.composition.title.starts_with("editor "));
    let rows: i64 = sqlx::query_scalar("SELECT count(*) FROM composition_revisions")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(rows, 2, "a refused save writes nothing");
}

async fn futures_saved(tasks: impl Iterator<Item = tokio::task::JoinHandle<SaveResult>>) -> usize {
    let mut saved = 0;
    for task in tasks.collect::<Vec<_>>() {
        if matches!(task.await.unwrap(), SaveResult::Saved { .. }) {
            saved += 1;
        }
    }
    saved
}

#[sqlx::test(migrations = "../valled/migrations")]
#[ignore = "requires DATABASE_URL with permission to create an isolated test database"]
async fn store_db_saved_revisions_cannot_be_rewritten(pool: PgPool) {
    save(&api(&pool), &complete_composition(), layout(10.0), 0).await;
    for statement in [
        "UPDATE composition_revisions SET title = 'rewritten'",
        "DELETE FROM composition_revisions",
    ] {
        let error = sqlx::query(statement).execute(&pool).await.unwrap_err();
        assert!(error.to_string().contains("immutable"), "{error}");
    }
}

#[sqlx::test(migrations = "../valled/migrations")]
#[ignore = "requires DATABASE_URL with permission to create an isolated test database"]
async fn store_db_a_submission_names_the_revision_it_deployed(pool: PgPool) {
    let composition = complete_composition();
    let digest = resolve(&composition).composition_digest;
    let api = api(&pool);
    let saved = save(&api, &composition, layout(10.0), 0).await;

    let receipt = api
        .commit_composition(Request::new(deploy(1, &digest, "press-1")))
        .await
        .unwrap()
        .into_inner();
    assert!(receipt.accepted, "{:?}", receipt.plan);

    // The link is a row, written with the submission.
    let link = sqlx::query(
        "SELECT cs.revision, cs.content_digest, cs.composition_digest, s.source \
         FROM composition_submissions cs JOIN virlang_submissions s ON s.id = cs.submission_id \
         WHERE cs.submission_id = $1::uuid",
    )
    .bind(&receipt.submission_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(link.get::<i64, _>("revision"), 1);
    assert_eq!(
        link.get::<String, _>("content_digest"),
        saved.content_digest
    );
    assert_eq!(link.get::<String, _>("composition_digest"), digest);
    assert_eq!(
        link.get::<String, _>("source"),
        lower(&composition).unwrap().source
    );

    // Retries — same key after a restart, or another press — never duplicate.
    let restarted = super::store_db_tests::api(&pool);
    for key in ["press-1", "press-2"] {
        let retry = restarted
            .commit_composition(Request::new(deploy(1, &digest, key)))
            .await
            .unwrap()
            .into_inner();
        assert!(retry.replayed);
        assert_eq!(retry.submission_id, receipt.submission_id);
        assert_eq!(retry.source.unwrap().revision, 1);
    }
    let submissions: i64 = sqlx::query_scalar("SELECT count(*) FROM virlang_submissions")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(submissions, 1);

    // The draft moves on; what was submitted does not.
    let mut edited = composition.clone();
    edited.symbols[1].label = "Extract 10-Q".into();
    assert_eq!(save(&restarted, &edited, layout(10.0), 1).await.revision, 2);
    let opened = load(&restarted, 0).await;
    assert_eq!((opened.revision, opened.deployed_revision), (2, 1));
    assert_eq!(opened.deployed_composition_digest, digest);

    let status = restarted
        .get_composition_submission(Request::new(GetCompositionSubmissionRequest {
            space_id: "sec-research".into(),
            submission_id: receipt.submission_id.clone(),
        }))
        .await
        .unwrap()
        .into_inner();
    let source = status.source.expect("status names its revision");
    assert_eq!((source.revision, source.composition_digest), (1, digest));
}
