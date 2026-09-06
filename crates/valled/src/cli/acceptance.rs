//! `valled acceptance` — the end-to-end check, in Rust.
//!
//! The demo script grew stream-baseline helpers but never a verdict, so
//! "did the pipeline work?" stayed a human reading log output. This is that
//! verdict: it inspects the same live stack an operator would, prints a
//! stable JSON report, and exits non-zero when any check fails.
//!
//! The checks are ordered the way a failure should be diagnosed — runner
//! health first (did anything start?), then the result envelope (did the
//! worker publish?), then the materialized bytes (did the object land, and is
//! it what we expect?), then dead letters (did anything fail on the way?).
//! Each one reports independently, so a run tells you everything that is
//! wrong at once rather than only the first thing.

use std::{sync::Arc, time::Duration};

use object_store::{ObjectStore, ObjectStoreExt, aws::AmazonS3Builder, path::Path};
use serde::Serialize;
use valle_core::transport::ResultEnvelope;

use crate::proto::aux::{boolean, optional, required};

use super::AcceptanceArgs;

/// Substrings the CSV vertical slice is expected to produce when none are
/// given: the two companies in `companies.csv`.
const DEFAULT_EXPECTED: [&str; 2] = ["Apple", "Microsoft"];

const POLL_INTERVAL: Duration = Duration::from_millis(500);

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Check {
    pub name: &'static str,
    pub passed: bool,
    pub detail: String,
}

impl Check {
    fn pass(name: &'static str, detail: impl Into<String>) -> Self {
        Self {
            name,
            passed: true,
            detail: detail.into(),
        }
    }

    fn fail(name: &'static str, detail: impl Into<String>) -> Self {
        Self {
            name,
            passed: false,
            detail: detail.into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AcceptanceReport {
    pub world_id: String,
    pub runner_id: String,
    pub passed: bool,
    pub checks: Vec<Check>,
}

impl AcceptanceReport {
    pub fn new(world_id: &str, runner_id: &str, checks: Vec<Check>) -> Self {
        Self {
            world_id: world_id.to_owned(),
            runner_id: runner_id.to_owned(),
            passed: checks.iter().all(|check| check.passed),
            checks,
        }
    }
}

pub async fn run(args: &AcceptanceArgs) -> anyhow::Result<()> {
    let expected = if args.expect_contains.is_empty() {
        DEFAULT_EXPECTED.map(str::to_owned).to_vec()
    } else {
        args.expect_contains.clone()
    };

    let mut checks = Vec::new();
    checks.push(runners_are_healthy(args).await);

    let jetstream = async_nats::jetstream::new(async_nats::connect(&args.nats_url).await?);
    let stream_name = work_stream_name(&args.world_id);
    let stream = jetstream
        .get_stream(&stream_name)
        .await
        .map_err(|error| anyhow::anyhow!("could not open stream `{stream_name}`: {error}"))?;

    let commands_subject = format!("valle.worlds.{}.{}.commands", args.world_id, args.runner_id);
    let dead_subject = format!(
        "valle.worlds.{}.{}.runs.dead",
        args.world_id, args.runner_id
    );

    match await_result(&stream, &commands_subject, args.timeout_seconds).await {
        Ok(Some(envelope)) => {
            checks.push(Check::pass(
                "result_published",
                format!(
                    "binding `{}` published {} output(s) for job {}",
                    envelope.binding_id,
                    envelope.outputs.len(),
                    envelope.job_id
                ),
            ));
            checks.extend(verify_outputs(args, &envelope, &expected).await);
        }
        Ok(None) => checks.push(Check::fail(
            "result_published",
            format!(
                "no result reached `{commands_subject}` within {} seconds",
                args.timeout_seconds
            ),
        )),
        Err(error) => checks.push(Check::fail("result_published", error.to_string())),
    }

    checks.push(no_dead_letters(&stream, &dead_subject).await);

    let report = AcceptanceReport::new(&args.world_id, &args.runner_id, checks);
    println!("{}", serde_json::to_string_pretty(&report)?);

    anyhow::ensure!(
        report.passed,
        "acceptance failed: {}",
        report
            .checks
            .iter()
            .filter(|check| !check.passed)
            .map(|check| check.name)
            .collect::<Vec<_>>()
            .join(", ")
    );
    Ok(())
}

/// Reads the runner rows the actuator wrote for the world's newest deployment.
async fn runners_are_healthy(args: &AcceptanceArgs) -> Check {
    const QUERY: &str = r#"
SELECT worker.worker_id, worker.status, worker.last_error
FROM deployment_workers AS worker
JOIN system_deployments AS deployment ON deployment.id = worker.deployment_id
WHERE deployment.id = (
    SELECT id FROM system_deployments
    WHERE system_id = $1
    ORDER BY created_at DESC
    LIMIT 1
)
ORDER BY worker.worker_id
"#;

    let repository = match super::connect(&args.database_url).await {
        Ok(repository) => repository,
        Err(error) => return Check::fail("runners_healthy", error.to_string()),
    };

    let rows = sqlx::query_as::<_, (String, String, Option<String>)>(QUERY)
        .bind(&args.world_id)
        .fetch_all(repository.pool())
        .await;
    let rows = match rows {
        Ok(rows) => rows,
        Err(error) => return Check::fail("runners_healthy", error.to_string()),
    };

    if rows.is_empty() {
        return Check::fail(
            "runners_healthy",
            format!("world `{}` has no deployed runners", args.world_id),
        );
    }
    let unhealthy = rows
        .iter()
        .filter(|(_, status, _)| status != "healthy")
        .map(|(id, status, error)| match error {
            Some(error) => format!("{id} is {status}: {error}"),
            None => format!("{id} is {status}"),
        })
        .collect::<Vec<_>>();

    if unhealthy.is_empty() {
        Check::pass(
            "runners_healthy",
            format!("{} runner(s) healthy", rows.len()),
        )
    } else {
        Check::fail("runners_healthy", unhealthy.join("; "))
    }
}

/// Polls the commands subject until a result envelope appears.
async fn await_result(
    stream: &async_nats::jetstream::stream::Stream,
    subject: &str,
    timeout_seconds: u64,
) -> anyhow::Result<Option<ResultEnvelope>> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(timeout_seconds);
    loop {
        if let Some(payload) = last_message(stream, subject).await? {
            return Ok(Some(serde_json::from_slice(&payload)?));
        }
        if tokio::time::Instant::now() >= deadline {
            return Ok(None);
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Reads the exact bytes the worker materialized and checks them.
///
/// The envelope's `ObjectRef` is the authority for *where* the result is; the
/// object store is the authority for *what* it contains. Checking both is the
/// point — an envelope claiming a size while MinIO holds something else is
/// exactly the failure this is meant to catch.
async fn verify_outputs(
    args: &AcceptanceArgs,
    envelope: &ResultEnvelope,
    expected: &[String],
) -> Vec<Check> {
    let Some(output) = envelope.outputs.first() else {
        return vec![Check::fail(
            "result_object",
            "the result envelope carries no outputs",
        )];
    };

    let store = match object_store(output.object.bucket()) {
        Ok(store) => store,
        Err(error) => return vec![Check::fail("result_object", error.to_string())],
    };

    let bytes = match read_object(store.as_ref(), output.object.object_key()).await {
        Ok(bytes) => bytes,
        Err(error) => {
            return vec![Check::fail(
                "result_object",
                format!(
                    "could not read {}/{}: {error}",
                    output.object.bucket(),
                    output.object.object_key()
                ),
            )];
        }
    };

    let mut checks = vec![Check::pass(
        "result_object",
        format!(
            "{}/{} is present ({} records)",
            output.object.bucket(),
            output.object.object_key(),
            output.emitted_records
        ),
    )];

    checks.push(if bytes.len() as u64 == args.expect_bytes {
        Check::pass(
            "result_size",
            format!("result is exactly {} bytes", args.expect_bytes),
        )
    } else {
        Check::fail(
            "result_size",
            format!(
                "result is {} bytes; expected {}",
                bytes.len(),
                args.expect_bytes
            ),
        )
    });

    // The reference is content-addressed, so a mismatch here means the object
    // was replaced after publication — worth failing loudly rather than
    // trusting the envelope.
    let digest = blake3::hash(&bytes).to_hex().to_string();
    checks.push(if digest == output.object.digest().hex() {
        Check::pass("result_digest", "stored bytes match the published digest")
    } else {
        Check::fail(
            "result_digest",
            format!(
                "stored bytes hash to {digest}, but the envelope published {}",
                output.object.digest().hex()
            ),
        )
    });

    let text = String::from_utf8_lossy(&bytes);
    let missing = expected
        .iter()
        .filter(|needle| !text.contains(needle.as_str()))
        .cloned()
        .collect::<Vec<_>>();
    checks.push(if missing.is_empty() {
        Check::pass(
            "result_contents",
            format!("contains {}", expected.join(", ")),
        )
    } else {
        Check::fail("result_contents", format!("missing {}", missing.join(", ")))
    });

    checks
}

async fn no_dead_letters(stream: &async_nats::jetstream::stream::Stream, subject: &str) -> Check {
    match last_message(stream, subject).await {
        Ok(None) => Check::pass("no_dead_letters", format!("`{subject}` is empty")),
        Ok(Some(payload)) => Check::fail(
            "no_dead_letters",
            format!(
                "a dead letter exists on `{subject}`: {}",
                String::from_utf8_lossy(&payload)
            ),
        ),
        Err(error) => Check::fail("no_dead_letters", error.to_string()),
    }
}

/// Last message on a subject, treating "there is none" as `None` rather than
/// an error — an empty dead-letter subject is the success case, and JetStream
/// reports it the same way it reports a subject nothing has published to yet.
async fn last_message(
    stream: &async_nats::jetstream::stream::Stream,
    subject: &str,
) -> anyhow::Result<Option<Vec<u8>>> {
    match stream.get_last_raw_message_by_subject(subject).await {
        Ok(message) => Ok(Some(AsRef::<[u8]>::as_ref(&message.payload).to_vec())),
        Err(error) => {
            let text = error.to_string();
            if text.contains("no message") || text.contains("not found") {
                Ok(None)
            } else {
                Err(anyhow::anyhow!("could not read `{subject}`: {text}"))
            }
        }
    }
}

async fn read_object(store: &dyn ObjectStore, key: &str) -> anyhow::Result<Vec<u8>> {
    let result = store.get(&Path::parse(key)?).await?;
    Ok(result.bytes().await?.to_vec())
}

fn object_store(bucket: &str) -> anyhow::Result<Arc<dyn ObjectStore>> {
    Ok(Arc::new(
        AmazonS3Builder::new()
            .with_endpoint(required("MINIO_ENDPOINT")?)
            .with_bucket_name(bucket)
            .with_region(optional("MINIO_REGION", "us-east-1"))
            .with_access_key_id(required("MINIO_ACCESS_KEY")?)
            .with_secret_access_key(required("MINIO_SECRET_KEY")?)
            .with_allow_http(boolean("MINIO_ALLOW_HTTP", false)?)
            .with_virtual_hosted_style_request(false)
            .build()?,
    ))
}

/// Must match `deploy::runtime::docker::stream_name`.
fn work_stream_name(world_id: &str) -> String {
    let world = world_id
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() {
                character.to_ascii_uppercase()
            } else {
                '_'
            }
        })
        .collect::<String>();
    format!("VALLE_WORK_{world}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_report_fails_when_any_check_fails() {
        let report = AcceptanceReport::new(
            "demo",
            "csv",
            vec![Check::pass("a", "fine"), Check::fail("b", "not fine")],
        );
        assert!(!report.passed);
    }

    #[test]
    fn a_report_passes_only_when_every_check_passes() {
        let report = AcceptanceReport::new(
            "demo",
            "csv",
            vec![Check::pass("a", "fine"), Check::pass("b", "fine")],
        );
        assert!(report.passed);
    }

    #[test]
    fn stream_names_match_the_actuator() {
        assert_eq!(work_stream_name("sec-research"), "VALLE_WORK_SEC_RESEARCH");
    }
}
