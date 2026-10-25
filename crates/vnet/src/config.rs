//! CLI/env configuration, in the same `clap` + env-backed style as
//! `vworker`'s `bootstrap.rs`.

use clap::{Args, Parser, Subcommand};

#[derive(Debug, Parser)]
#[command(
    name = "vnet",
    about = "Capture harvester: verifies staged captures, commits WARC records to Parquet, emits durable receipts"
)]
pub struct Startup {
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Probe the broker streams and both object stores (write/read/delete).
    Check(HarvesterConfig),
    /// Development helper: create vnet's file-backed capture, receipt and DLQ streams.
    InitStreams(HarvesterConfig),
    /// Run the durable consumer until SIGTERM/SIGINT (flushes and ACKs before exit).
    Run(HarvesterConfig),
}

#[derive(Debug, Clone, Args)]
pub struct HarvesterConfig {
    #[arg(long, env = "VNET_NATS_URL", default_value = "nats://127.0.0.1:4222")]
    pub nats_url: String,

    /// File holding the NATS token (mode 0600). Never pass the token itself.
    #[arg(long, env = "VNET_NATS_TOKEN_FILE")]
    pub nats_token_file: Option<std::path::PathBuf>,

    #[arg(long, env = "VNET_NATS_CREDENTIALS_FILE")]
    pub nats_credentials_file: Option<std::path::PathBuf>,

    /// Permit an unauthenticated loopback broker (development only).
    #[arg(long, env = "VNET_ALLOW_INSECURE_LOCAL")]
    pub allow_insecure_local: bool,

    /// Subject vproxy publishes capture-reference envelopes to.
    #[arg(long, env = "VNET_CAPTURE_SUBJECT", default_value = "vnet.capture")]
    pub capture_subject: String,

    /// Subject durable capture receipts are published to (vdupe consumes it).
    #[arg(long, env = "VNET_RECEIPT_SUBJECT", default_value = "vnet.receipt")]
    pub receipt_subject: String,

    /// Quarantine for corrupt, conflicting or undeliverable capture references.
    #[arg(long, env = "VNET_DEAD_LETTER_SUBJECT", default_value = "vnet.dlq")]
    pub dead_letter_subject: String,

    #[arg(long, env = "VNET_CONSUMER_NAME", default_value = "vnet")]
    pub consumer_name: String,

    /// vproxy's staging store: `file:///dir` or `s3://bucket` (MINIO_* env).
    #[arg(long, env = "VNET_STAGING_URL")]
    pub staging_url: String,

    /// Key prefix vproxy stages under (must match vproxy's `staging.prefix`).
    #[arg(long, env = "VNET_STAGING_PREFIX", default_value = "")]
    pub staging_prefix: String,

    /// Evidence store for Parquet batches and the capture-ID index.
    #[arg(long, env = "VNET_OUTPUT_URL")]
    pub output_url: String,

    /// Key prefix for Parquet batches, e.g. `captures`.
    #[arg(long, env = "VNET_OUTPUT_PREFIX", default_value = "captures")]
    pub output_prefix: String,

    /// Key prefix for the capture-ID lookup index.
    #[arg(long, env = "VNET_INDEX_PREFIX", default_value = "index")]
    pub index_prefix: String,

    /// Ceiling on one staged body. Larger captures are quarantined.
    #[arg(long, env = "VNET_MAX_CAPTURE_BYTES", default_value_t = 128 * 1024 * 1024)]
    pub max_capture_bytes: u64,

    /// Concurrent staged-object verifications.
    #[arg(long, env = "VNET_VERIFY_CONCURRENCY", default_value_t = 8)]
    pub verify_concurrency: usize,

    /// Flush the pending Parquet batch once it reaches this many rows.
    #[arg(long, env = "VNET_BATCH_MAX_ROWS", default_value_t = 500)]
    pub batch_max_rows: usize,

    /// Flush once pending WARC-record bytes reach this size.
    #[arg(long, env = "VNET_BATCH_MAX_BYTES", default_value_t = 64 * 1024 * 1024)]
    pub batch_max_bytes: usize,

    /// Force a flush after this long so receipts are not delayed by a trickle.
    #[arg(long, env = "VNET_BATCH_FLUSH_INTERVAL_MS", default_value_t = 1_000)]
    pub batch_flush_interval_ms: u64,

    /// Redelivery timeout for un-ACKed capture references.
    #[arg(long, env = "VNET_ACK_WAIT_SECONDS", default_value_t = 60)]
    pub ack_wait_seconds: u64,

    /// Delivered-but-uncommitted capture references (bounds pending memory).
    #[arg(long, env = "VNET_MAX_ACK_PENDING", default_value_t = 1_000)]
    pub max_ack_pending: i64,

    /// Deliveries of a reference whose staged object is missing before quarantine.
    #[arg(long, env = "VNET_MISSING_OBJECT_ATTEMPTS", default_value_t = 5)]
    pub missing_object_attempts: i64,
}

impl HarvesterConfig {
    pub fn validate(&self) -> anyhow::Result<()> {
        anyhow::ensure!(
            self.batch_max_rows >= 1 && self.batch_max_bytes >= 1024,
            "batch limits too small"
        );
        anyhow::ensure!(
            self.verify_concurrency >= 1,
            "verify_concurrency must be positive"
        );
        anyhow::ensure!(
            (i64::try_from(self.batch_max_rows)? + i64::try_from(self.verify_concurrency)?)
                <= self.max_ack_pending,
            "max_ack_pending must cover batch_max_rows + verify_concurrency"
        );
        anyhow::ensure!(
            self.batch_flush_interval_ms < self.ack_wait_seconds * 1000 / 2,
            "flush interval must be well under ack_wait"
        );
        anyhow::ensure!(
            !self.consumer_name.contains('.'),
            "consumer name cannot contain dots"
        );
        let subjects = [
            &self.capture_subject,
            &self.receipt_subject,
            &self.dead_letter_subject,
        ];
        for (index, subject) in subjects.iter().enumerate() {
            anyhow::ensure!(
                subject.split('.').all(|p| !p.is_empty()
                    && p.bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))),
                "expected exact NATS subject without wildcards"
            );
            anyhow::ensure!(
                !subjects[..index].contains(subject),
                "subjects must be distinct"
            );
        }
        Ok(())
    }
}
