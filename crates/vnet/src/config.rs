//! CLI/env configuration, in the same `clap` + env-backed style as
//! `vworker`'s `bootstrap.rs`.

use clap::{Args, Parser, Subcommand};

#[derive(Debug, Parser)]
#[command(
    name = "vnet",
    about = "Capture harvester: WARC assembly + Parquet batching"
)]
pub struct Startup {
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Validate configuration and connectivity without consuming captures.
    Check(HarvesterConfig),
    /// Run the harvester: consume captures, assemble WARC records, write Parquet.
    Run(HarvesterConfig),
}

#[derive(Debug, Clone, Args)]
pub struct HarvesterConfig {
    /// NATS URL for the placeholder `NatsChunkSource` ingest adapter.
    #[arg(long, env = "VNET_NATS_URL", default_value = "nats://127.0.0.1:4222")]
    pub nats_url: String,

    /// Subject vproxy publishes chunked capture envelopes to.
    #[arg(long, env = "VNET_INGEST_SUBJECT", default_value = "vnet.capture")]
    pub ingest_subject: String,

    /// Object-store bucket Parquet batches are written to.
    #[arg(long, env = "VNET_OUTPUT_BUCKET")]
    pub output_bucket: String,

    /// Key prefix under the bucket, e.g. `edgar/raw`.
    #[arg(long, env = "VNET_OUTPUT_PREFIX", default_value = "captures")]
    pub output_prefix: String,

    /// Ceiling on a single in-flight capture's assembled body, in bytes.
    /// Guards one runaway response, not the whole process's memory budget.
    #[arg(long, env = "VNET_MAX_CAPTURE_BYTES", default_value_t = 128 * 1024 * 1024)]
    pub max_capture_bytes: u64,

    /// Flush the pending Parquet batch once it reaches this many rows.
    #[arg(long, env = "VNET_BATCH_MAX_ROWS", default_value_t = 5_000)]
    pub batch_max_rows: usize,

    /// Flush the pending Parquet batch once pending WARC-record bytes
    /// reach this size, even if `batch_max_rows` hasn't been hit — keeps
    /// a run of large filings from growing one batch unreasonably large.
    #[arg(long, env = "VNET_BATCH_MAX_BYTES", default_value_t = 64 * 1024 * 1024)]
    pub batch_max_bytes: usize,

    /// Force a flush after this many seconds even if neither threshold
    /// above is hit, so a slow trickle of captures doesn't sit unflushed.
    #[arg(long, env = "VNET_BATCH_FLUSH_INTERVAL_SECONDS", default_value_t = 60)]
    pub batch_flush_interval_seconds: u64,

    #[arg(long, env = "VNET_HEALTH_FILE", default_value = "/tmp/vnet-health")]
    pub health_file: std::path::PathBuf,
}
