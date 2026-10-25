//! Bounded-concurrency load run for the page-capture path. Acts as an
//! authenticated producer: submits N signed page jobs to vdupe, then waits for
//! vnet's durable receipts and reports throughput and submit→receipt latency.
//!
//! NATS_URL=... NATS_TOKEN_FILE=... cargo run --release -p vproxy --example loadgen -- \
//!   --page-authority page-authority.json --producer deno-simple --key-file producer.key --jobs 2000
use async_nats::jetstream::{self, consumer};
use clap::Parser;
use futures_util::StreamExt;
use std::{
    collections::HashMap,
    time::{Duration, Instant},
};
use vcapture::{
    capture::CaptureReceipt,
    instructions::TemplateRef,
    page::{
        PageFetchJob, PageFetchSubmission, PageMethod, SIGNATURE_HEADER, capture_id,
        sign_submission,
    },
};

#[derive(Parser)]
struct Args {
    #[arg(long)]
    page_authority: std::path::PathBuf,
    #[arg(long)]
    producer: String,
    #[arg(long)]
    key_file: std::path::PathBuf,
    #[arg(long, default_value_t = 1000)]
    jobs: usize,
    #[arg(long, default_value_t = 100)]
    batch: usize,
    #[arg(long, default_value = "docs")]
    target: String,
    #[arg(long, default_value = "/pages/load")]
    path: String,
    #[arg(long, default_value = "research")]
    profile: String,
    #[arg(long, default_value = "html")]
    policy: String,
    /// Observation window; defaults to a fresh one so every run is new work.
    #[arg(long)]
    window: Option<String>,
    #[arg(long, default_value_t = 300)]
    timeout_seconds: u64,
    /// Pace submissions at this many jobs/second (default: submit everything at once).
    #[arg(long)]
    rate: Option<f64>,
}

fn percentile(sorted: &[Duration], p: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    let index = ((sorted.len() as f64 - 1.0) * p).round() as usize;
    sorted[index].as_secs_f64() * 1000.0
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let args = Args::parse();
    let authority: vdupe::page::PageAuthority =
        serde_json::from_slice(&std::fs::read(&args.page_authority)?)?;
    let key = std::fs::read(&args.key_file)?;
    let key = key.trim_ascii();
    let url = std::env::var("NATS_URL")?;
    let token = std::fs::read_to_string(std::env::var("NATS_TOKEN_FILE")?)?
        .trim()
        .to_owned();
    let js = jetstream::new(
        async_nats::ConnectOptions::new()
            .token(token)
            .connect(&url)
            .await?,
    );
    let window = args
        .window
        .unwrap_or_else(|| format!("load-{}", chrono::Utc::now().timestamp_millis()));

    // Subscribe before submitting so no receipt is missed.
    let stream = js
        .get_stream(js.stream_by_subject(&authority.receipt_subject).await?)
        .await?;
    let receipts: consumer::PullConsumer = stream
        .create_consumer(consumer::pull::Config {
            deliver_policy: consumer::DeliverPolicy::New,
            ack_policy: consumer::AckPolicy::None,
            filter_subject: authority.receipt_subject.clone(),
            ..Default::default()
        })
        .await?;
    // Drain receipts concurrently from the start: an idle ephemeral consumer
    // is deleted by the server, so it must be pulled while submitting.
    let (tx, mut received) = tokio::sync::mpsc::unbounded_channel::<(String, Instant)>();
    let mut messages = receipts.messages().await?;
    tokio::spawn(async move {
        while let Some(Ok(message)) = messages.next().await {
            if let Ok(receipt) = serde_json::from_slice::<CaptureReceipt>(&message.payload)
                && tx.send((receipt.capture_id, Instant::now())).is_err()
            {
                break;
            }
        }
    });

    let jobs: Vec<PageFetchJob> = (0..args.jobs)
        .map(|i| PageFetchJob {
            schema_version: 1,
            target: args.target.clone(),
            method: PageMethod::Get,
            path: format!("{}?i={i}", args.path),
            user_agent_profile: args.profile.clone(),
            capture_policy: args.policy.clone(),
            observation_key: format!("load@{window}"),
            instruction: TemplateRef::fetch_page(),
            producer_ref: None,
        })
        .collect();
    let mut submitted: HashMap<String, Instant> = HashMap::with_capacity(jobs.len());
    let started = Instant::now();
    for (index, chunk) in jobs.chunks(args.batch).enumerate() {
        if let Some(rate) = args.rate {
            let due = started + Duration::from_secs_f64((index * args.batch) as f64 / rate);
            tokio::time::sleep_until(due.into()).await;
        }
        let payload = serde_json::to_vec(&PageFetchSubmission {
            schema_version: 1,
            producer_id: args.producer.clone(),
            jobs: chunk.to_vec(),
        })?;
        let mut headers = async_nats::HeaderMap::new();
        headers.insert(SIGNATURE_HEADER, sign_submission(key, &payload)?.as_str());
        js.publish_with_headers(authority.input_subject.clone(), headers, payload.into())
            .await?
            .await?;
        let now = Instant::now();
        for job in chunk {
            submitted.insert(capture_id(&authority.key(job)?)?, now);
        }
    }
    let submit_elapsed = started.elapsed();

    let mut latencies = Vec::with_capacity(submitted.len());
    let mut seen = std::collections::HashSet::new();
    let mut duplicates = 0usize;
    let deadline = Instant::now() + Duration::from_secs(args.timeout_seconds);
    while seen.len() < submitted.len() {
        let remaining = deadline.saturating_duration_since(Instant::now());
        let Ok(Some((capture, at))) = tokio::time::timeout(remaining, received.recv()).await else {
            break;
        };
        if let Some(sent) = submitted.get(&capture) {
            if seen.insert(capture) {
                latencies.push(at.saturating_duration_since(*sent));
            } else {
                duplicates += 1;
            }
        }
    }
    let elapsed = started.elapsed();
    latencies.sort();
    let report = serde_json::json!({
        "jobs": submitted.len(),
        "paced_rate": args.rate,
        "receipts": seen.len(),
        "duplicate_receipts": duplicates,
        "submit_seconds": submit_elapsed.as_secs_f64(),
        "elapsed_seconds": elapsed.as_secs_f64(),
        "throughput_receipts_per_second": seen.len() as f64 / elapsed.as_secs_f64(),
        "latency_ms": {
            "p50": percentile(&latencies, 0.50),
            "p90": percentile(&latencies, 0.90),
            "p99": percentile(&latencies, 0.99),
            "max": percentile(&latencies, 1.0),
        },
    });
    println!("{}", serde_json::to_string_pretty(&report)?);
    anyhow::ensure!(seen.len() == submitted.len(), "missing receipts");
    Ok(())
}
