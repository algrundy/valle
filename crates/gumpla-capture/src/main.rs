use anyhow::Result;
use gumpla_capture::engine::{CaptureEngine, EngineConfig};
use std::env;

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .init();

    let cfg = EngineConfig {
        addr: env_or("GUMPLA_CAPTURE_ADDR", "0.0.0.0:7879"),
        warc_output_dir: env_or("WARC_OUTPUT_DIR", "/tmp/gumpla-warcs"),
        warc_prefix: env_or("WARC_PREFIX", "gumpla"),
        max_warc_bytes: env_or("MAX_WARC_BYTES", "83886080").parse()?,
    };

    CaptureEngine::new(cfg).run().await
}

fn env_or(key: &str, fallback: &str) -> String {
    env::var(key).unwrap_or_else(|_| fallback.to_string())
}
