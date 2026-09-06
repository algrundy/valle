use std::{future::Future, path::Path, time::Duration};

use anyhow::Context as _;
use serde::Serialize;
use uuid::Uuid;

use crate::{
    data::pgsql::postgres::PostgresRepository,
    proto::{
        domain::{NewSubmission, SubmissionOutcome, SubmissionReceipt, SubmissionStatus},
        error::ControlPlaneError,
    },
};

use super::SubmitArgs;

/// Upper bound for one Valang source file accepted into the local inbox.
pub const MAX_SOURCE_BYTES: usize = 1024 * 1024;

/// Default DSN matching compose.yaml's local development stack.
pub const DEFAULT_DATABASE_URL: &str = "postgres://valle:valle@127.0.0.1:5432/valle";

/// How often a waiting submit re-reads the submission row.
const WAIT_POLL_INTERVAL: Duration = Duration::from_millis(250);

/// The daemon never revisits these states, so a wait may stop at them.
pub fn is_terminal(status: &str) -> bool {
    matches!(status, "compiled" | "rejected")
}

/// A validated source file and its BLAKE3 digest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceFile {
    pub source: String,
    pub source_digest: String,
}

pub fn load_source(path: &Path) -> anyhow::Result<SourceFile> {
    let bytes = std::fs::read(path)
        .with_context(|| format!("could not read source file {}", path.display()))?;
    validate_source(&path.display().to_string(), &bytes)
}

/// Validation shared by the CLI and tests: non-empty, bounded, UTF-8 source,
/// with the digest computed over the exact submitted bytes.
pub fn validate_source(name: &str, bytes: &[u8]) -> anyhow::Result<SourceFile> {
    anyhow::ensure!(!bytes.is_empty(), "source file {name} is empty");
    anyhow::ensure!(
        bytes.len() <= MAX_SOURCE_BYTES,
        "source file {name} is {} bytes; the limit is {MAX_SOURCE_BYTES} bytes",
        bytes.len()
    );
    let source = String::from_utf8(bytes.to_vec())
        .map_err(|_| anyhow::anyhow!("source file {name} is not valid UTF-8"))?;
    anyhow::ensure!(
        !source.trim().is_empty(),
        "source file {name} contains no Valang source"
    );
    let source_digest = blake3::hash(source.as_bytes()).to_hex().to_string();
    Ok(SourceFile {
        source,
        source_digest,
    })
}

/// The stable JSON printed by `valled submit`.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SubmitReport {
    pub submission_id: Uuid,
    pub status: String,
    pub source_digest: String,
    pub outcome: SubmissionOutcome,
    pub wait: Option<WaitReport>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct WaitReport {
    pub seconds: u64,
    pub timed_out: bool,
    pub result: Option<SubmissionStatus>,
}

/// How one bounded wait ended.
#[derive(Debug, Clone, PartialEq)]
pub enum WaitOutcome {
    Terminal(SubmissionStatus),
    TimedOut(Option<SubmissionStatus>),
}

/// Poll `fetch` until the submission reaches a terminal state or the timeout
/// expires. The wait is always bounded: it never outlives `timeout` by more
/// than one in-flight fetch.
pub async fn wait_for_terminal<F, Fut>(
    mut fetch: F,
    timeout: Duration,
    poll_interval: Duration,
) -> Result<WaitOutcome, ControlPlaneError>
where
    F: FnMut() -> Fut,
    Fut: Future<Output = Result<Option<SubmissionStatus>, ControlPlaneError>>,
{
    let deadline = tokio::time::Instant::now() + timeout;
    let mut last_seen = None;
    loop {
        if let Some(status) = fetch().await? {
            if is_terminal(&status.status) {
                return Ok(WaitOutcome::Terminal(status));
            }
            last_seen = Some(status);
        }
        let now = tokio::time::Instant::now();
        if now >= deadline {
            return Ok(WaitOutcome::TimedOut(last_seen));
        }
        let remaining = deadline.saturating_duration_since(now);
        tokio::time::sleep(remaining.min(poll_interval)).await;
    }
}

pub async fn run(args: &SubmitArgs) -> anyhow::Result<()> {
    let source = load_source(&args.file)?;
    let repository = super::connect(&args.database_url).await?;
    let receipt = submit_once(&repository, args, source).await?;

    let (status, wait) = match args.wait_seconds {
        None => (receipt.status.clone(), None),
        Some(seconds) => {
            let outcome = wait_for_terminal(
                || repository.submission_status(receipt.submission_id),
                Duration::from_secs(seconds),
                WAIT_POLL_INTERVAL,
            )
            .await?;
            let (timed_out, result) = match outcome {
                WaitOutcome::Terminal(status) => (false, Some(status)),
                WaitOutcome::TimedOut(status) => (true, status),
            };
            let status = result
                .as_ref()
                .map_or_else(|| receipt.status.clone(), |found| found.status.clone());
            (
                status,
                Some(WaitReport {
                    seconds,
                    timed_out,
                    result,
                }),
            )
        }
    };

    let report = SubmitReport {
        submission_id: receipt.submission_id,
        status,
        source_digest: receipt.source_digest,
        outcome: receipt.outcome,
        wait,
    };
    println!("{}", serde_json::to_string_pretty(&report)?);

    if let Some(wait) = &report.wait
        && wait.timed_out
    {
        anyhow::bail!(
            "submission {} did not reach a terminal state within {} seconds",
            report.submission_id,
            wait.seconds
        );
    }
    Ok(())
}

async fn submit_once(
    repository: &PostgresRepository,
    args: &SubmitArgs,
    source: SourceFile,
) -> Result<SubmissionReceipt, ControlPlaneError> {
    repository
        .submit_submission(&NewSubmission {
            id: Uuid::now_v7(),
            source: source.source,
            source_digest: source.source_digest,
            profile: args.profile.clone(),
            author_plane: args.author_plane.clone(),
            tenant_id: Some(args.tenant_id.clone()),
            submitted_by: args.submitted_by.clone(),
            idempotency_key: args.idempotency_key.clone(),
        })
        .await
}
