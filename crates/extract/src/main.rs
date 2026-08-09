mod configures;

use std::{path::PathBuf, sync::Arc};

use extract::{ExtractSubsystem, ExtractWorker, ExtractWorkerConfig};
use vrun::{ModuleCache, Vrun};

use configures::{
    configure_artifacts, configure_component_engine, configure_output_publisher, configure_work_bus,
};

#[derive(Debug, Clone)]
pub(crate) struct Config {
    // NATS
    pub(crate) nats_url: String,
    pub(crate) nats_stream: String,
    pub(crate) nats_consumer: String,
    pub(crate) nats_subject: String,
    pub(crate) nats_maximum_deliveries: i64,

    // MinIO
    pub(crate) minio_endpoint: String,
    pub(crate) minio_bucket: String,
    pub(crate) minio_region: String,
    pub(crate) minio_access_key: String,
    pub(crate) minio_secret_key: String,
    pub(crate) minio_allow_http: bool,

    // Artifact storage
    pub(crate) artifact_cache: PathBuf,
    pub(crate) maximum_artifact_bytes: u64,

    // Vrun
    pub(crate) maximum_compiled_bytes: usize,

    // Extract worker
    pub(crate) maximum_descriptor_bytes: u64,
    pub(crate) maximum_manifest_bytes: u64,
    pub(crate) dead_letter_after_attempt: u32,
}

impl Config {
    pub(crate) fn from_environment() -> anyhow::Result<Self> {
        let maximum_compiled_bytes = usize::try_from(unsigned(
            "EXTRACT_MAXIMUM_COMPILED_BYTES",
            512 * 1024 * 1024,
        )?)?;

        let dead_letter_after_attempt =
            u32::try_from(unsigned("EXTRACT_DEAD_LETTER_AFTER_ATTEMPT", 3)?)?;

        let nats_maximum_deliveries =
            i64::try_from(unsigned("EXTRACT_NATS_MAXIMUM_DELIVERIES", 4)?)?;

        Ok(Self {
            nats_url: optional("NATS_URL", "nats://127.0.0.1:4222"),
            nats_stream: optional("EXTRACT_NATS_STREAM", "VIRGIL_JOBS"),
            nats_consumer: optional("EXTRACT_NATS_CONSUMER", "EXTRACT"),
            nats_subject: optional("EXTRACT_NATS_SUBJECT", "virgil.jobs.extract"),
            nats_maximum_deliveries,

            minio_endpoint: optional("MINIO_ENDPOINT", "http://127.0.0.1:9000"),
            minio_bucket: optional("VIRGIL_COMPONENT_BUCKET", "virgil-components"),
            minio_region: optional("MINIO_REGION", "us-east-1"),
            minio_access_key: required("MINIO_ACCESS_KEY")?,
            minio_secret_key: required("MINIO_SECRET_KEY")?,
            minio_allow_http: boolean("MINIO_ALLOW_HTTP", false)?,

            artifact_cache: PathBuf::from(optional(
                "EXTRACT_ARTIFACT_CACHE",
                "./target/extract-artifacts",
            )),
            maximum_artifact_bytes: unsigned("EXTRACT_MAXIMUM_ARTIFACT_BYTES", 256 * 1024 * 1024)?,

            maximum_compiled_bytes,

            maximum_descriptor_bytes: unsigned(
                "EXTRACT_MAXIMUM_DESCRIPTOR_BYTES",
                4 * 1024 * 1024,
            )?,
            maximum_manifest_bytes: unsigned("EXTRACT_MAXIMUM_MANIFEST_BYTES", 4 * 1024 * 1024)?,
            dead_letter_after_attempt,
        })
    }

    fn print_startup_summary(&self) {
        eprintln!("starting Extract");
        eprintln!("  NATS URL: {}", self.nats_url);
        eprintln!("  NATS stream: {}", self.nats_stream);
        eprintln!("  NATS consumer: {}", self.nats_consumer);
        eprintln!("  NATS subject: {}", self.nats_subject);
        eprintln!("  MinIO endpoint: {}", self.minio_endpoint);
        eprintln!("  MinIO bucket: {}", self.minio_bucket);
        eprintln!("  artifact cache: {}", self.artifact_cache.display());
        eprintln!("  artifact limit: {} bytes", self.maximum_artifact_bytes);
        eprintln!("  delivery limit: {}", self.nats_maximum_deliveries);
    }
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let configuration = Config::from_environment()?;

    configuration.print_startup_summary();

    eprintln!("configuring artifact resolver");
    let artifacts = configure_artifacts(&configuration).await?;

    eprintln!("configuring component engine");
    let engine = configure_component_engine(&configuration).await?;

    eprintln!("configuring NATS work bus");
    let bus = configure_work_bus(&configuration).await?;

    eprintln!("configuring output publisher");
    let publisher = configure_output_publisher(&configuration).await?;

    eprintln!("starting compiled-component cache");
    let modules = ModuleCache::spawn(configuration.maximum_compiled_bytes)?;

    let runtime = Arc::new(Vrun::new(engine, modules));

    let subsystem = Arc::new(ExtractSubsystem::new(publisher));

    let worker = ExtractWorker::new(
        ExtractWorkerConfig {
            maximum_descriptor_bytes: configuration.maximum_descriptor_bytes,

            maximum_manifest_bytes: configuration.maximum_manifest_bytes,

            dead_letter_after_attempt: configuration.dead_letter_after_attempt,
        },
        bus,
        artifacts,
        runtime,
        subsystem,
    )?;

    eprintln!("Extract is listening on {}", configuration.nats_subject);

    worker.run().await
}

fn required(name: &str) -> anyhow::Result<String> {
    match std::env::var(name) {
        Ok(value) if !value.trim().is_empty() => Ok(value),

        Ok(_) => anyhow::bail!("{name} cannot be empty"),

        Err(std::env::VarError::NotPresent) => {
            anyhow::bail!("{name} is required")
        }

        Err(error) => Err(error.into()),
    }
}

fn optional(name: &str, default: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| default.to_owned())
}

fn unsigned(name: &str, default: u64) -> anyhow::Result<u64> {
    match std::env::var(name) {
        Ok(value) => value
            .parse()
            .map_err(|error| anyhow::anyhow!("{name} must be an unsigned integer: {error}")),

        Err(std::env::VarError::NotPresent) => Ok(default),

        Err(error) => Err(error.into()),
    }
}

fn boolean(name: &str, default: bool) -> anyhow::Result<bool> {
    match std::env::var(name) {
        Ok(value) => match value.trim().to_ascii_lowercase().as_str() {
            "true" | "1" | "yes" | "on" => Ok(true),

            "false" | "0" | "no" | "off" => Ok(false),

            _ => anyhow::bail!(
                "{name} must be one of: \
                     true, false, 1, 0, yes, no, on, off"
            ),
        },

        Err(std::env::VarError::NotPresent) => Ok(default),

        Err(error) => Err(error.into()),
    }
}
