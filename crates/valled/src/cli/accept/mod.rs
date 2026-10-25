//! Job-specific end-to-end acceptance for a deployed world.
mod aux;
mod proto;

use std::{sync::Arc, time::Duration};

use crate::{
    cli::accept::{
        aux::{await_result, await_runners_healthy, matching_dead_letter, verify_outputs},
        proto::{AcceptanceReport, Check, JobIdentity},
    },
    service::ControlPlane,
};

use super::{AcceptanceArgs, schedule};
use crate::deploy::runtime::{COMMANDS_STREAM, DEAD_LETTER_STREAM};

pub async fn run(args: &AcceptanceArgs) -> anyhow::Result<()> {
    let mut work = schedule::load_work(&args.work_file)?;
    let world_id = work.world_id.clone();
    // Scheduling is idempotent by key, and an acceptance run must observe a
    // fresh result, so each run schedules under its own derived key.
    work.idempotency_key = format!(
        "{}-acceptance-{}",
        work.idempotency_key,
        uuid::Uuid::now_v7()
    );
    let request = work.into_request()?;

    let jetstream = async_nats::jetstream::new(async_nats::connect(&args.nats_url).await?);
    let commands = jetstream
        .get_stream(COMMANDS_STREAM)
        .await
        .map_err(|error| {
            anyhow::anyhow!(
                "result stream `{COMMANDS_STREAM}` is unavailable; deploy the world first: {error}"
            )
        })?;
    let dead_letters = jetstream
        .get_stream(DEAD_LETTER_STREAM)
        .await
        .map_err(|error| {
            anyhow::anyhow!(
                "dead-letter stream `{DEAD_LETTER_STREAM}` is unavailable; deploy the world first: {error}"
            )
        })?;
    let result_baseline = commands.cached_info().state.last_sequence;
    let dead_letter_baseline = dead_letters.cached_info().state.last_sequence;

    let repository = super::connect(&args.database_url).await?;
    let runner_check = await_runners_healthy(
        &repository,
        &world_id,
        Duration::from_secs(args.timeout_seconds),
    )
    .await;
    if !runner_check.passed {
        anyhow::bail!("acceptance cannot schedule work: {}", runner_check.detail);
    }

    let control = ControlPlane::new(Arc::new(repository));
    let dispatch = control.schedule(request).await?;
    let commands_subject = dispatch
        .subject
        .strip_suffix(".runs")
        .map(|prefix| format!("{prefix}.commands"))
        .ok_or_else(|| anyhow::anyhow!("work subject does not end in `.runs`"))?;
    let dead_letter_subject = format!("{}.dead", dispatch.subject);
    let identity = JobIdentity {
        world_id,
        runner_id: dispatch.envelope.tram_id.clone(),
        job_id: dispatch.envelope.job.id.clone(),
        execution_id: dispatch.envelope.job.execution.execution_id.clone(),
        trace_id: dispatch.envelope.job.execution.trace_id.clone(),
    };

    let mut checks = vec![runner_check];
    match await_result(
        &commands,
        &commands_subject,
        result_baseline,
        &identity,
        Duration::from_secs(args.timeout_seconds),
    )
    .await
    {
        Ok(Some(envelope)) => {
            checks.push(Check::pass(
                "result_published",
                format!("matched result for job {}", identity.job_id),
            ));
            checks.extend(verify_outputs(args, &envelope).await);
        }
        Ok(None) => checks.push(Check::fail(
            "result_published",
            format!(
                "no matching result reached `{commands_subject}` within {} seconds",
                args.timeout_seconds
            ),
        )),
        Err(error) => checks.push(Check::fail("result_published", error.to_string())),
    }

    checks.push(
        matching_dead_letter(
            &dead_letters,
            &dead_letter_subject,
            dead_letter_baseline,
            &identity,
        )
        .await,
    );

    let report = AcceptanceReport::new(&identity, checks);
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
