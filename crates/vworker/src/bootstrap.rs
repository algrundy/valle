use std::path::PathBuf;

use clap::{Args, Parser, Subcommand};
use serde::{Deserialize, Serialize};
use uuid::Uuid;
use valle_core::plans::{RuntimeLane, TramPlan};

use crate::{PlanBlobStore, service_resources::ServiceIdentity};

const MAXIMUM_PLAN_BYTES: usize = 4 * 1024 * 1024;

#[derive(Debug, Parser)]
#[command(name = "vworker", about = "Generic valle component worker")]
pub struct Startup {
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Retrieve and validate a worker plan without starting runtime adapters.
    Check(WorkerBootstrap),
    /// DEVELOPMENT: supervise one content-pinned native service on this host.
    SuperviseNative {
        #[arg(long)]
        launch: PathBuf,
    },
    /// Retrieve a worker plan, assemble adapters, and consume work.
    Run(WorkerBootstrap),
    /// Check only the local worker heartbeat used by container probes.
    Health(HealthCheck),
    /// Decrypt this deployment's sealed resources into the shared in-memory
    /// volume, then exit. This is an init-container step: it is the only
    /// place the private service identity is ever read, and the
    /// long-running worker never runs it.
    PrepareNativeService(PrepareNativeService),
}

/// Arguments for the sealed-resource init container.
///
/// Every one of these is injected separately by Valled. None is derived from
/// another or inferred from the pod, so a single wrong value fails the
/// envelope's context check rather than being quietly reconstructed.
#[derive(Debug, Clone, Args)]
pub struct PrepareNativeService {
    /// The JSON array of sealed envelopes from this runner's service plan.
    /// Ciphertext only — safe to carry in the pod spec.
    #[arg(long, env = "VWORKER_SEALED_RESOURCES_JSON")]
    pub sealed_resources_json: String,

    /// The mounted private age identity. Read once, here, and mounted into no
    /// other container.
    #[arg(long, env = "VWORKER_SERVICE_IDENTITY_FILE")]
    pub identity_file: PathBuf,

    /// The memory-backed volume shared with the Sact service, which mounts it
    /// read-only.
    #[arg(
        long,
        env = "VWORKER_SERVICE_RESOURCE_DIR",
        default_value = "/run/valle/resources"
    )]
    pub output_directory: PathBuf,

    #[arg(long, env = "VWORKER_DEPLOYMENT_ID")]
    pub deployment_id: Uuid,

    #[arg(long, env = "VWORKER_WORLD_ID")]
    pub world_id: String,

    #[arg(long, env = "VWORKER_RUNNER_ID")]
    pub runner_id: String,

    #[arg(long, env = "VWORKER_SERVICE_ID")]
    pub service_id: String,
}

impl PrepareNativeService {
    /// The pod identity every sealed envelope must name.
    pub fn identity(&self) -> anyhow::Result<ServiceIdentity> {
        anyhow::ensure!(
            !self.deployment_id.is_nil(),
            "the deployment id for a sealed-resource bundle is nil"
        );
        validate_segment("world id", &self.world_id)?;
        validate_segment("runner id", &self.runner_id)?;
        validate_segment("service id", &self.service_id)?;
        Ok(ServiceIdentity {
            deployment_id: self.deployment_id,
            world_id: self.world_id.clone(),
            runner_id: self.runner_id.clone(),
            service_id: self.service_id.clone(),
        })
    }
}

#[derive(Debug, Clone, Args)]
pub struct HealthCheck {
    #[arg(
        long,
        env = "VWORKER_HEALTH_FILE",
        default_value = "/tmp/vworker-health"
    )]
    pub health_file: PathBuf,

    #[arg(long, env = "VWORKER_HEALTH_MAX_AGE_SECONDS", default_value_t = 90)]
    pub maximum_age_seconds: u64,

    /// Also require the pod-local native service to report ready. Valled uses
    /// this on service-lane startup and readiness probes.
    #[arg(long)]
    pub native_service_readiness: bool,

    /// Also require the pod-local native service to report live. Valled uses
    /// this on the service-lane liveness probe, so a wedged Sact process is
    /// restarted rather than leaving the pod unready forever. Deliberately
    /// separate from readiness: a backend outage must not restart anything.
    #[arg(long)]
    pub native_service_liveness: bool,
}

#[derive(Debug, Clone, Args)]
pub struct WorkerBootstrap {
    /// Logical object-store registration used for the deployment plan.
    #[arg(long, env = "VWORKER_PLAN_STORE", default_value = "primary")]
    pub plan_store: String,

    /// MinIO bucket containing the JSON deployment plan.
    #[arg(long, env = "VWORKER_PLAN_BUCKET")]
    pub plan_bucket: String,

    /// Immutable MinIO object key containing the JSON deployment plan.
    #[arg(long, env = "VWORKER_PLAN_KEY")]
    pub plan_key: String,

    /// Optional expected lowercase BLAKE3 digest for the exact JSON bytes.
    #[arg(long, env = "VWORKER_PLAN_BLAKE3")]
    pub expected_blake3: Option<String>,

    /// Writable root for verified artifacts and compiled components.
    #[arg(
        long,
        env = "VWORKER_CACHE_ROOT",
        default_value = "./target/vworker-cache"
    )]
    pub cache_root: std::path::PathBuf,

    /// Local heartbeat file; this is deliberately independent of Snoop.
    #[arg(
        long,
        env = "VWORKER_HEALTH_FILE",
        default_value = "/tmp/vworker-health"
    )]
    pub health_file: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanObjectRef {
    pub store_id: String,
    pub bucket: String,
    pub key: String,
}

#[derive(Debug, Clone)]
pub struct PlanSource {
    pub object: PlanObjectRef,
    pub digest: String,
    pub plan: TramPlan,
}

#[derive(Debug, Clone, Serialize)]
pub struct PlanSummary<'a> {
    pub store_id: &'a str,
    pub bucket: &'a str,
    pub key: &'a str,
    pub digest_algorithm: &'static str,
    pub digest: &'a str,
    pub lane: RuntimeLane,
    pub system: &'a str,
    pub tram: &'a str,
    pub bindings: usize,
    pub maximum_concurrency: u32,
    pub input_transport: &'static str,
    pub output_transport: &'static str,
}

impl WorkerBootstrap {
    pub fn plan_object(&self) -> anyhow::Result<PlanObjectRef> {
        validate_segment("plan store", &self.plan_store)?;
        validate_segment("plan bucket", &self.plan_bucket)?;
        validate_key(&self.plan_key)?;
        Ok(PlanObjectRef {
            store_id: self.plan_store.clone(),
            bucket: self.plan_bucket.clone(),
            key: self.plan_key.clone(),
        })
    }

    pub async fn load_plan(&self, blobs: &dyn PlanBlobStore) -> anyhow::Result<PlanSource> {
        let object = self.plan_object()?;
        let bytes = blobs.get(&object, MAXIMUM_PLAN_BYTES).await?;
        anyhow::ensure!(!bytes.is_empty(), "worker plan object is empty");
        anyhow::ensure!(
            bytes.len() <= MAXIMUM_PLAN_BYTES,
            "worker plan exceeds the {}-byte startup limit",
            MAXIMUM_PLAN_BYTES
        );
        let digest = blake3::hash(&bytes).to_hex().to_string();
        if let Some(expected) = &self.expected_blake3 {
            validate_digest(expected)?;
            anyhow::ensure!(
                digest == expected.to_ascii_lowercase(),
                "worker plan digest mismatch"
            );
        }
        let plan: TramPlan = serde_json::from_slice(&bytes)?;
        plan.validate()?;
        Ok(PlanSource {
            object,
            digest,
            plan,
        })
    }
}

impl PlanSource {
    pub fn summary(&self) -> PlanSummary<'_> {
        use valle_core::plans::{InputTransport, OutputTransport};

        let input_transport = match &self.plan.transport.input {
            InputTransport::Local => "local",
            InputTransport::Nats { .. } => "nats",
        };
        let output_transport = match &self.plan.transport.output {
            OutputTransport::Stdout => "stdout",
            OutputTransport::Nats { .. } => "nats",
        };
        PlanSummary {
            store_id: &self.object.store_id,
            bucket: &self.object.bucket,
            key: &self.object.key,
            digest_algorithm: "blake3",
            digest: &self.digest,
            lane: self
                .plan
                .runtime_lane()
                .expect("a loaded plan has already been validated"),
            system: &self.plan.system_id,
            tram: &self.plan.tram_id,
            maximum_concurrency: self.plan.worker.maximum_concurrency,
            input_transport,
            output_transport,
            bindings: self.plan.bindings.len(),
        }
    }
}

fn validate_digest(value: &str) -> anyhow::Result<()> {
    anyhow::ensure!(
        value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit()),
        "expected plan digest must contain 64 hexadecimal characters"
    );
    Ok(())
}

fn validate_segment(label: &str, value: &str) -> anyhow::Result<()> {
    anyhow::ensure!(!value.trim().is_empty(), "{label} is empty");
    anyhow::ensure!(
        value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-')),
        "{label} contains an unsupported character"
    );
    Ok(())
}

fn validate_key(value: &str) -> anyhow::Result<()> {
    anyhow::ensure!(!value.starts_with('/'), "plan object key must be relative");
    anyhow::ensure!(
        !value.contains('\\'),
        "plan object key must use forward slashes"
    );
    anyhow::ensure!(
        !value.split('/').any(|part| matches!(part, "" | "." | "..")),
        "plan object key contains an unsafe path segment"
    );
    Ok(())
}
