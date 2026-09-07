//! Job-specific end-to-end acceptance for the local Docker runtime.

use std::{sync::Arc, time::Duration};

use object_store::{ObjectStore, ObjectStoreExt, aws::AmazonS3Builder, path::Path};
use serde::{Deserialize, Serialize};
use valle_core::transport::{ResultEnvelope, WorkEnvelope};

use crate::{
    cli::accept::proto::{Check, DeadLetter, JobIdentity, POLL_INTERVAL},
    proto::aux::{boolean, optional, required},
    service::ControlPlane,
};

use super::{AcceptanceArgs, schedule};
use crate::deploy::runtime::docker::{COMMANDS_STREAM, DEAD_LETTER_STREAM};

pub async fn await_runners_healthy(
    repository: &crate::data::pgsql::postgres::PostgresRepository,
    world_id: &str,
    timeout: Duration,
) -> Check {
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
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        match sqlx::query_as::<_, (String, String, Option<String>)>(QUERY)
            .bind(world_id)
            .fetch_all(repository.pool())
            .await
        {
            Ok(rows)
                if !rows.is_empty() && rows.iter().all(|(_, status, _)| status == "healthy") =>
            {
                return Check::pass(
                    "runners_healthy",
                    format!("{} runner(s) healthy", rows.len()),
                );
            }
            Ok(rows) if rows.iter().any(|(_, status, _)| status == "failed") => {
                let failures = rows
                    .iter()
                    .filter(|(_, status, _)| status == "failed")
                    .map(|(id, _, error)| {
                        format!("{id}: {}", error.as_deref().unwrap_or("unknown failure"))
                    })
                    .collect::<Vec<_>>()
                    .join("; ");
                return Check::fail("runners_healthy", failures);
            }
            Ok(_) => {}
            Err(error) => return Check::fail("runners_healthy", error.to_string()),
        }
        if tokio::time::Instant::now() >= deadline {
            return Check::fail(
                "runners_healthy",
                format!(
                    "world `{world_id}` did not become healthy in {} seconds",
                    timeout.as_secs()
                ),
            );
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

pub async fn await_result(
    stream: &async_nats::jetstream::stream::Stream,
    subject: &str,
    baseline: u64,
    identity: &JobIdentity,
    timeout: Duration,
) -> anyhow::Result<Option<ResultEnvelope>> {
    let deadline = tokio::time::Instant::now() + timeout;
    let mut next_sequence = baseline.saturating_add(1);
    loop {
        if let Some(message) = first_message_at_or_after(stream, subject, next_sequence).await? {
            next_sequence = message.sequence.saturating_add(1);
            let result: ResultEnvelope = serde_json::from_slice(&message.payload)?;
            if identity.matches_result(&result) {
                return Ok(Some(result));
            }
            continue;
        }
        if tokio::time::Instant::now() >= deadline {
            return Ok(None);
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

pub async fn matching_dead_letter(
    stream: &async_nats::jetstream::stream::Stream,
    subject: &str,
    baseline: u64,
    identity: &JobIdentity,
) -> Check {
    let mut next_sequence = baseline.saturating_add(1);
    loop {
        let message = match first_message_at_or_after(stream, subject, next_sequence).await {
            Ok(Some(message)) => message,
            Ok(None) => {
                return Check::pass(
                    "no_dead_letters",
                    format!("no dead letter was created for job {}", identity.job_id),
                );
            }
            Err(error) => return Check::fail("no_dead_letters", error.to_string()),
        };
        next_sequence = message.sequence.saturating_add(1);
        let dead: DeadLetter = match serde_json::from_slice(&message.payload) {
            Ok(dead) => dead,
            Err(error) => return Check::fail("no_dead_letters", error.to_string()),
        };
        let work: WorkEnvelope = match serde_json::from_slice(&dead.payload) {
            Ok(work) => work,
            Err(error) => return Check::fail("no_dead_letters", error.to_string()),
        };
        if identity.matches_work(&work) {
            return Check::fail(
                "no_dead_letters",
                format!("job {} was dead-lettered: {}", identity.job_id, dead.reason),
            );
        }
    }
}

pub async fn first_message_at_or_after(
    stream: &async_nats::jetstream::stream::Stream,
    subject: &str,
    sequence: u64,
) -> anyhow::Result<Option<async_nats::jetstream::message::StreamMessage>> {
    match stream
        .get_first_raw_message_by_subject(subject, sequence)
        .await
    {
        Ok(message) => Ok(Some(message)),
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

pub async fn verify_outputs(args: &AcceptanceArgs, envelope: &ResultEnvelope) -> Vec<Check> {
    if envelope.outputs.len() != 1 {
        return vec![Check::fail(
            "output_contract",
            format!(
                "received {} outputs; expected exactly one",
                envelope.outputs.len()
            ),
        )];
    }
    let output = &envelope.outputs[0];
    let mut checks = Vec::new();
    checks.push(if output.contract.as_str() == args.expect_contract {
        Check::pass(
            "output_contract",
            format!("contract is `{}`", args.expect_contract),
        )
    } else {
        Check::fail(
            "output_contract",
            format!(
                "contract is `{}`; expected `{}`",
                output.contract.as_str(),
                args.expect_contract
            ),
        )
    });
    checks.push(if output.emitted_records == args.expect_records {
        Check::pass(
            "record_count",
            format!("{} records emitted", args.expect_records),
        )
    } else {
        Check::fail(
            "record_count",
            format!(
                "{} records emitted; expected {}",
                output.emitted_records, args.expect_records
            ),
        )
    });

    let store = match object_store(output.object.bucket()) {
        Ok(store) => store,
        Err(error) => {
            checks.push(Check::fail("result_object", error.to_string()));
            return checks;
        }
    };
    let bytes = match read_object(store.as_ref(), output.object.object_key()).await {
        Ok(bytes) => bytes,
        Err(error) => {
            checks.push(Check::fail("result_object", error.to_string()));
            return checks;
        }
    };
    checks.push(Check::pass(
        "result_object",
        format!(
            "{}/{} exists",
            output.object.bucket(),
            output.object.object_key()
        ),
    ));

    let actual_size = bytes.len() as u64;
    checks.push(
        if actual_size == args.expect_bytes && actual_size == output.object.size_bytes() {
            Check::pass(
                "result_size",
                format!("result is exactly {actual_size} bytes"),
            )
        } else {
            Check::fail(
                "result_size",
                format!(
                    "stored={}, reference={}, expected={}",
                    actual_size,
                    output.object.size_bytes(),
                    args.expect_bytes
                ),
            )
        },
    );

    let digest = blake3::hash(&bytes).to_hex().to_string();
    checks.push(if digest == output.object.digest().hex() {
        Check::pass("result_digest", "stored bytes match the published digest")
    } else {
        Check::fail(
            "result_digest",
            "stored bytes do not match the published digest",
        )
    });
    checks.push(
        match validate_csv_demo_records(&bytes, args.expect_records) {
            Ok(()) => Check::pass(
                "result_contents",
                "Apple and Microsoft records match exactly",
            ),
            Err(error) => Check::fail("result_contents", error.to_string()),
        },
    );
    checks
}

pub fn validate_csv_demo_records(bytes: &[u8], expected_records: u64) -> anyhow::Result<()> {
    let actual: serde_json::Value = serde_json::from_slice(bytes)?;
    let records = actual
        .as_array()
        .ok_or_else(|| anyhow::anyhow!("result is not a JSON array"))?;
    anyhow::ensure!(
        records.len() as u64 == expected_records,
        "JSON record count does not match"
    );
    let expected = serde_json::json!([
        {"cik":"0000320193","name":"Apple, Inc.","revenue":"391035000000"},
        {"cik":"0000789019","name":"Microsoft Corporation","revenue":"245122000000"}
    ]);
    anyhow::ensure!(
        actual == expected,
        "records are missing, duplicated, reordered, or incorrect"
    );
    Ok(())
}

pub async fn read_object(store: &dyn ObjectStore, key: &str) -> anyhow::Result<Vec<u8>> {
    let result = store.get(&Path::parse(key)?).await?;
    Ok(result.bytes().await?.to_vec())
}

pub fn object_store(bucket: &str) -> anyhow::Result<Arc<dyn ObjectStore>> {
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
