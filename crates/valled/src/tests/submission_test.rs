//! Focused tests for the local submission CLI: source validation, argument
//! defaults, idempotent replay and conflict, stable status serialization,
//! and bounded waiting.

use std::{
    collections::VecDeque,
    future,
    sync::{Arc, Mutex},
    time::Duration,
};

use clap::Parser as _;
use uuid::Uuid;

use crate::{
    cli::{Cli, Command, submit},
    proto::{
        domain::{
            NewSubmission, SubmissionDeploymentStatus, SubmissionOutcome, SubmissionRunnerStatus,
            SubmissionStatus,
        },
        error::ControlPlaneError,
    },
};

// ---------------------------------------------------------------------
// source validation and digest generation
// ---------------------------------------------------------------------

#[test]
fn validate_source_rejects_an_empty_file() {
    let error = submit::validate_source("empty.val", b"").unwrap_err();
    assert!(error.to_string().contains("empty"), "unexpected: {error}");
}

#[test]
fn validate_source_rejects_whitespace_only_source() {
    let error = submit::validate_source("blank.val", b"  \n\t \n").unwrap_err();
    assert!(
        error.to_string().contains("no Valang source"),
        "unexpected: {error}"
    );
}

#[test]
fn validate_source_rejects_invalid_utf8() {
    let error = submit::validate_source("binary.val", &[0xff, 0xfe, 0xfd]).unwrap_err();
    assert!(error.to_string().contains("UTF-8"), "unexpected: {error}");
}

#[test]
fn validate_source_rejects_a_file_over_the_size_limit() {
    let bytes = vec![b'x'; submit::MAX_SOURCE_BYTES + 1];
    let error = submit::validate_source("huge.val", &bytes).unwrap_err();
    assert!(
        error.to_string().contains("the limit is"),
        "unexpected: {error}"
    );
}

#[test]
fn validate_source_accepts_a_file_at_the_size_limit() {
    let bytes = vec![b'x'; submit::MAX_SOURCE_BYTES];
    let source = submit::validate_source("limit.val", &bytes).unwrap();
    assert_eq!(source.source.len(), submit::MAX_SOURCE_BYTES);
}

#[test]
fn validate_source_computes_the_blake3_digest_of_the_exact_bytes() {
    let text = "world demo {\n version: 1.0.0\n systems: []\n}\n";
    let source = submit::validate_source("demo.val", text.as_bytes()).unwrap();
    assert_eq!(source.source, text);
    assert_eq!(
        source.source_digest,
        blake3::hash(text.as_bytes()).to_hex().to_string()
    );
    assert_eq!(source.source_digest.len(), 64);
}

#[test]
fn validate_source_digest_changes_with_the_bytes() {
    let one = submit::validate_source("a.val", b"world a { version: 1.0.0 }").unwrap();
    let two = submit::validate_source("b.val", b"world b { version: 1.0.0 }").unwrap();
    assert_ne!(one.source_digest, two.source_digest);
}

// ---------------------------------------------------------------------
// CLI argument defaults and validation
// ---------------------------------------------------------------------

fn parse(args: &[&str]) -> Result<Cli, clap::Error> {
    Cli::try_parse_from(args)
}

#[test]
fn no_subcommand_selects_the_daemon() {
    let cli = parse(&["valled"]).unwrap();
    assert!(cli.command.is_none());
}

#[test]
fn run_subcommand_selects_the_daemon() {
    let cli = parse(&["valled", "run"]).unwrap();
    assert!(matches!(cli.command, Some(Command::Run)));
}

#[test]
fn submit_requires_a_file_and_an_idempotency_key() {
    assert!(parse(&["valled", "submit"]).is_err());
    assert!(parse(&["valled", "submit", "--file", "a.val"]).is_err());
    assert!(parse(&["valled", "submit", "--idempotency-key", "k"]).is_err());
}

#[test]
fn submit_defaults_to_the_local_development_values() {
    let cli = parse(&[
        "valled",
        "submit",
        "--file",
        "a.val",
        "--idempotency-key",
        "k",
    ])
    .unwrap();
    let Some(Command::Submit(args)) = cli.command else {
        panic!("expected submit args");
    };
    assert_eq!(args.profile, "valle");
    assert_eq!(args.author_plane, "system");
    assert_eq!(args.tenant_id, "system");
    assert_eq!(args.submitted_by, "valled-cli");
    assert_eq!(args.wait_seconds, None);
    assert_eq!(args.database_url, submit::DEFAULT_DATABASE_URL);
}

#[test]
fn submit_validates_profile_author_plane_and_wait() {
    let base = [
        "valled",
        "submit",
        "--file",
        "a.val",
        "--idempotency-key",
        "k",
    ];

    let mut args = base.to_vec();
    args.extend(["--profile", "cobol"]);
    assert!(parse(&args).is_err());

    let mut args = base.to_vec();
    args.extend(["--author-plane", "public"]);
    assert!(parse(&args).is_err());

    // The wait is always bounded; zero would mean "poll once, forever-ish".
    let mut args = base.to_vec();
    args.extend(["--wait-seconds", "0"]);
    assert!(parse(&args).is_err());

    let mut args = base.to_vec();
    args.extend(["--wait-seconds", "90", "--profile", "felix"]);
    let cli = parse(&args).unwrap();
    let Some(Command::Submit(args)) = cli.command else {
        panic!("expected submit args");
    };
    assert_eq!(args.profile, "felix");
    assert_eq!(args.wait_seconds, Some(90));
}

#[test]
fn submit_rejects_an_empty_idempotency_key() {
    assert!(
        parse(&[
            "valled",
            "submit",
            "--file",
            "a.val",
            "--idempotency-key",
            ""
        ])
        .is_err()
    );
}

#[test]
fn status_requires_a_submission_uuid() {
    assert!(parse(&["valled", "status"]).is_err());
    assert!(parse(&["valled", "status", "--submission-id", "nope"]).is_err());
    let cli = parse(&[
        "valled",
        "status",
        "--submission-id",
        "00000000-0000-0000-0000-000000000042",
    ])
    .unwrap();
    let Some(Command::Status(args)) = cli.command else {
        panic!("expected status args");
    };
    assert_eq!(
        args.submission_id,
        Uuid::parse_str("00000000-0000-0000-0000-000000000042").unwrap()
    );
}

// ---------------------------------------------------------------------
// bounded waiting and terminal-state handling
// ---------------------------------------------------------------------

#[test]
fn terminal_states_match_the_submission_lifecycle() {
    assert!(submit::is_terminal("compiled"));
    assert!(submit::is_terminal("rejected"));
    assert!(!submit::is_terminal("pending"));
    assert!(!submit::is_terminal("compiling"));
}

/// One scripted fetcher: pops statuses in order, then repeats the last one.
fn scripted(
    statuses: &[&str],
) -> impl FnMut() -> future::Ready<Result<Option<SubmissionStatus>, ControlPlaneError>> {
    let queue = Arc::new(Mutex::new(
        statuses
            .iter()
            .map(|status| status.to_string())
            .collect::<VecDeque<_>>(),
    ));
    move || {
        let mut queue = queue.lock().unwrap();
        let status = match (queue.pop_front(), queue.front()) {
            (Some(status), _) => status,
            (None, Some(status)) => status.clone(),
            (None, None) => "pending".into(),
        };
        future::ready(Ok(Some(status_document(&status))))
    }
}

#[tokio::test]
async fn wait_returns_as_soon_as_the_state_is_terminal() {
    let started = std::time::Instant::now();
    let outcome = submit::wait_for_terminal(
        scripted(&["pending", "compiling", "compiled"]),
        Duration::from_secs(30),
        Duration::from_millis(1),
    )
    .await
    .unwrap();
    let submit::WaitOutcome::Terminal(status) = outcome else {
        panic!("expected a terminal outcome");
    };
    assert_eq!(status.status, "compiled");
    assert!(started.elapsed() < Duration::from_secs(5));
}

#[tokio::test]
async fn wait_is_bounded_when_nothing_becomes_terminal() {
    let started = std::time::Instant::now();
    let outcome = submit::wait_for_terminal(
        scripted(&["pending"]),
        Duration::from_millis(80),
        Duration::from_millis(10),
    )
    .await
    .unwrap();
    let submit::WaitOutcome::TimedOut(Some(status)) = outcome else {
        panic!("expected a timeout with the last observed status");
    };
    assert_eq!(status.status, "pending");
    let elapsed = started.elapsed();
    assert!(elapsed >= Duration::from_millis(80), "returned too early");
    assert!(
        elapsed < Duration::from_secs(5),
        "waited too long: {elapsed:?}"
    );
}

#[tokio::test]
async fn wait_tolerates_a_missing_submission_row() {
    let outcome = submit::wait_for_terminal(
        || future::ready(Ok(None)),
        Duration::from_millis(50),
        Duration::from_millis(10),
    )
    .await
    .unwrap();
    assert!(matches!(outcome, submit::WaitOutcome::TimedOut(None)));
}

// ---------------------------------------------------------------------
// stable status serialization
// ---------------------------------------------------------------------

fn status_document(status: &str) -> SubmissionStatus {
    SubmissionStatus {
        submission_id: Uuid::parse_str("00000000-0000-0000-0000-0000000000aa").unwrap(),
        status: status.into(),
        profile: "valle".into(),
        author_plane: "system".into(),
        tenant_id: Some("system".into()),
        submitted_by: "valled-cli".into(),
        source_digest: "a".repeat(64),
        manifest_digest: None,
        diagnostics: None,
        created_at: chrono::DateTime::from_timestamp(1_700_000_000, 0).unwrap(),
        claimed_at: None,
        completed_at: None,
        deployments: Vec::new(),
    }
}

#[test]
fn pending_status_serializes_to_the_stable_document() {
    let value = serde_json::to_value(status_document("pending")).unwrap();
    assert_eq!(
        value,
        serde_json::json!({
            "submission_id": "00000000-0000-0000-0000-0000000000aa",
            "status": "pending",
            "profile": "valle",
            "author_plane": "system",
            "tenant_id": "system",
            "submitted_by": "valled-cli",
            "source_digest": "a".repeat(64),
            "manifest_digest": null,
            "diagnostics": null,
            "created_at": "2023-11-14T22:13:20Z",
            "claimed_at": null,
            "completed_at": null,
            "deployments": []
        })
    );
}

#[test]
fn compiled_status_serializes_deployments_and_runners_in_a_stable_shape() {
    let mut document = status_document("compiled");
    document.manifest_digest = Some("b".repeat(64));
    document.claimed_at = Some(chrono::DateTime::from_timestamp(1_700_000_005, 0).unwrap());
    document.completed_at = Some(chrono::DateTime::from_timestamp(1_700_000_006, 0).unwrap());
    document.deployments = vec![SubmissionDeploymentStatus {
        deployment_id: Uuid::parse_str("00000000-0000-0000-0000-0000000000bb").unwrap(),
        system_id: "demo".into(),
        revision: 1,
        rollback_of: None,
        status: "planned".into(),
        created_at: chrono::DateTime::from_timestamp(1_700_000_006, 0).unwrap(),
        runners: vec![SubmissionRunnerStatus {
            runner_id: "csv".into(),
            runner_kind: "system_runner".into(),
            status: "planned".into(),
            plan_bucket: Some("valle-plans".into()),
            plan_key: Some("deployments/demo/runners/csv/".to_owned() + &"c".repeat(64) + ".json"),
            plan_digest: Some("c".repeat(64)),
            last_error: None,
        }],
    }];

    let value = serde_json::to_value(&document).unwrap();
    assert_eq!(
        value,
        serde_json::json!({
            "submission_id": "00000000-0000-0000-0000-0000000000aa",
            "status": "compiled",
            "profile": "valle",
            "author_plane": "system",
            "tenant_id": "system",
            "submitted_by": "valled-cli",
            "source_digest": "a".repeat(64),
            "manifest_digest": "b".repeat(64),
            "diagnostics": null,
            "created_at": "2023-11-14T22:13:20Z",
            "claimed_at": "2023-11-14T22:13:25Z",
            "completed_at": "2023-11-14T22:13:26Z",
            "deployments": [{
                "deployment_id": "00000000-0000-0000-0000-0000000000bb",
                "system_id": "demo",
                "revision": 1,
                "rollback_of": null,
                "status": "planned",
                "created_at": "2023-11-14T22:13:26Z",
                "runners": [{
                    "runner_id": "csv",
                    "runner_kind": "system_runner",
                    "status": "planned",
                    "plan_bucket": "valle-plans",
                    "plan_key": format!("deployments/demo/runners/csv/{}.json", "c".repeat(64)),
                    "plan_digest": "c".repeat(64),
                    "last_error": null
                }]
            }]
        })
    );
}

// ---------------------------------------------------------------------
// database-backed idempotency
// ---------------------------------------------------------------------

async fn test_repository() -> crate::data::pgsql::postgres::PostgresRepository {
    let url = std::env::var("VALLED_TEST_DATABASE_URL")
        .expect("VALLED_TEST_DATABASE_URL must be set for database tests");
    crate::cli::connect(&url).await.unwrap()
}

fn submission(key: &str, source: &str) -> NewSubmission {
    NewSubmission {
        id: Uuid::now_v7(),
        source: source.into(),
        source_digest: blake3::hash(source.as_bytes()).to_hex().to_string(),
        profile: "valle".into(),
        author_plane: "system".into(),
        tenant_id: Some("system".into()),
        submitted_by: "valled-tests".into(),
        idempotency_key: key.into(),
    }
}

#[tokio::test]
#[ignore = "requires VALLED_TEST_DATABASE_URL"]
async fn resubmitting_identical_data_replays_the_original_submission() {
    let repository = test_repository().await;
    let key = format!("replay-{}", Uuid::now_v7());

    let first = repository
        .submit_submission(&submission(&key, "world one { version: 1.0.0 }"))
        .await
        .unwrap();
    assert_eq!(first.outcome, SubmissionOutcome::Created);
    assert_eq!(first.status, "pending");

    // A retry generates a fresh UUIDv7 but must land on the original row.
    let second = repository
        .submit_submission(&submission(&key, "world one { version: 1.0.0 }"))
        .await
        .unwrap();
    assert_eq!(second.outcome, SubmissionOutcome::Replayed);
    assert_eq!(second.submission_id, first.submission_id);
    assert_eq!(second.source_digest, first.source_digest);
}

#[tokio::test]
#[ignore = "requires VALLED_TEST_DATABASE_URL"]
async fn reusing_a_key_with_different_source_conflicts() {
    let repository = test_repository().await;
    let key = format!("conflict-{}", Uuid::now_v7());
    repository
        .submit_submission(&submission(&key, "world one { version: 1.0.0 }"))
        .await
        .unwrap();

    let error = repository
        .submit_submission(&submission(&key, "world two { version: 1.0.0 }"))
        .await
        .unwrap_err();
    let ControlPlaneError::IdempotencyConflict { differences, .. } = error else {
        panic!("expected an idempotency conflict, got {error}");
    };
    assert!(differences.contains("source"), "unexpected: {differences}");
}

#[tokio::test]
#[ignore = "requires VALLED_TEST_DATABASE_URL"]
async fn reusing_a_key_with_different_metadata_conflicts() {
    let repository = test_repository().await;
    let key = format!("conflict-meta-{}", Uuid::now_v7());
    repository
        .submit_submission(&submission(&key, "world one { version: 1.0.0 }"))
        .await
        .unwrap();

    let mut changed = submission(&key, "world one { version: 1.0.0 }");
    changed.tenant_id = Some("other-tenant".into());
    let error = repository.submit_submission(&changed).await.unwrap_err();
    let ControlPlaneError::IdempotencyConflict { differences, .. } = error else {
        panic!("expected an idempotency conflict, got {error}");
    };
    assert!(
        differences.contains("tenant_id"),
        "unexpected: {differences}"
    );
}

#[tokio::test]
#[ignore = "requires VALLED_TEST_DATABASE_URL"]
async fn a_fresh_submission_is_observable_through_status() {
    let repository = test_repository().await;
    let key = format!("status-{}", Uuid::now_v7());
    let receipt = repository
        .submit_submission(&submission(&key, "world one { version: 1.0.0 }"))
        .await
        .unwrap();

    let status = repository
        .submission_status(receipt.submission_id)
        .await
        .unwrap()
        .expect("the row exists");
    assert_eq!(status.submission_id, receipt.submission_id);
    assert_eq!(status.status, "pending");
    assert_eq!(status.source_digest, receipt.source_digest);
    assert_eq!(status.manifest_digest, None);
    assert_eq!(status.diagnostics, None);
    assert!(status.claimed_at.is_none());
    assert!(status.completed_at.is_none());
    assert!(status.deployments.is_empty());

    // Unknown ids are a clean miss, not an error.
    assert!(
        repository
            .submission_status(Uuid::now_v7())
            .await
            .unwrap()
            .is_none()
    );
}
