use std::{path::PathBuf, time::Duration};

use crate::proto::aux::{boolean, optional, required};

#[derive(Debug, Clone)]
pub struct DockerRuntimeConfig {
    pub docker_binary: String,
    pub network: String,
    pub container_nats_url: String,
    pub control_nats_url: String,
    pub container_minio_endpoint: String,
    pub minio_region: String,
    pub minio_access_key: String,
    pub minio_secret_key: String,
    pub minio_allow_http: bool,
    pub minio_read_routes: String,
    pub output_store: String,
    pub output_bucket: String,
    pub descriptor_keys_json: String,
    pub clickhouse_url: Option<String>,
    pub postgres_url: Option<String>,
    /// Host-side age identity mounted only into service containers that have
    /// sealed resources. Never copied into an environment variable.
    pub service_identity_file: Option<PathBuf>,
    pub container_service_identity_file: String,
    pub health_timeout: Duration,
    pub health_poll: Duration,
    pub stream_max_age: Duration,
    /// How long ordinary scale-down waits for a retiring replica to stop on
    /// its own (SIGTERM, drain in-flight work) before forcing removal.
    pub shutdown_grace: Duration,
}

impl DockerRuntimeConfig {
    pub fn from_environment() -> anyhow::Result<Self> {
        Ok(Self {
            docker_binary: optional("VALLE_DOCKER_BINARY", "docker"),
            network: optional("VALLE_DOCKER_NETWORK", "valle_default"),
            container_nats_url: optional("VALLE_CONTAINER_NATS_URL", "nats://nats:4222"),
            control_nats_url: optional("NATS_URL", "nats://127.0.0.1:4222"),
            container_minio_endpoint: optional(
                "VALLE_CONTAINER_MINIO_ENDPOINT",
                "http://minio:9000",
            ),
            minio_region: optional("MINIO_REGION", "us-east-1"),
            minio_access_key: required("MINIO_ACCESS_KEY")?,
            minio_secret_key: required("MINIO_SECRET_KEY")?,
            minio_allow_http: boolean("MINIO_ALLOW_HTTP", false)?,
            minio_read_routes: optional(
                "VWORKER_MINIO_READ_ROUTES",
                "primary:valle-plans,primary:valle-evidence,primary:valle-components",
            ),
            output_store: optional("VWORKER_OUTPUT_STORE", "primary"),
            output_bucket: optional("VWORKER_OUTPUT_BUCKET", "valle-results"),
            descriptor_keys_json: required("VWORKER_DESCRIPTOR_KEYS_JSON")?,
            clickhouse_url: std::env::var("VWORKER_CLICKHOUSE_URL").ok(),
            postgres_url: std::env::var("VWORKER_POSTGRES_URL").ok(),
            service_identity_file: std::env::var_os("VALLED_SERVICE_IDENTITY_FILE")
                .map(PathBuf::from),
            container_service_identity_file: optional(
                "VALLE_CONTAINER_SERVICE_IDENTITY_FILE",
                "/run/secrets/valle/service-identity.age",
            ),
            health_timeout: Duration::from_secs(
                optional("VALLE_DOCKER_HEALTH_TIMEOUT_SECONDS", "90").parse()?,
            ),
            health_poll: Duration::from_millis(
                optional("VALLE_DOCKER_HEALTH_POLL_MS", "1000").parse()?,
            ),
            stream_max_age: Duration::from_secs(
                optional("VALLE_STREAM_MAX_AGE_SECONDS", "86400").parse()?,
            ),
            shutdown_grace: Duration::from_secs(
                optional("VALLE_DOCKER_SHUTDOWN_GRACE_SECONDS", "30").parse()?,
            ),
        })
    }

    pub fn control_from_environment() -> Self {
        Self {
            docker_binary: optional("VALLE_DOCKER_BINARY", "docker"),
            network: optional("VALLE_DOCKER_NETWORK", "valle_default"),
            container_nats_url: String::new(),
            control_nats_url: optional("NATS_URL", "nats://127.0.0.1:4222"),
            container_minio_endpoint: String::new(),
            minio_region: String::new(),
            minio_access_key: String::new(),
            minio_secret_key: String::new(),
            minio_allow_http: false,
            minio_read_routes: String::new(),
            output_store: String::new(),
            output_bucket: String::new(),
            descriptor_keys_json: String::new(),
            clickhouse_url: None,
            postgres_url: None,
            service_identity_file: None,
            container_service_identity_file: "/run/secrets/valle/service-identity.age".into(),
            health_timeout: Duration::from_secs(
                optional("VALLE_DOCKER_HEALTH_TIMEOUT_SECONDS", "90")
                    .parse()
                    .unwrap_or(90),
            ),
            health_poll: Duration::from_millis(
                optional("VALLE_DOCKER_HEALTH_POLL_MS", "1000")
                    .parse()
                    .unwrap_or(1000),
            ),
            stream_max_age: Duration::from_secs(86400),
            shutdown_grace: Duration::from_secs(
                optional("VALLE_DOCKER_SHUTDOWN_GRACE_SECONDS", "30")
                    .parse()
                    .unwrap_or(30),
            ),
        }
    }
}
