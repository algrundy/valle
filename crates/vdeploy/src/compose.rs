use std::collections::BTreeMap;

use serde::Serialize;

use crate::PublishedPlan;

#[derive(Debug, Clone)]
pub struct ComposeOptions {
    pub worker_image: String,
    pub worker_mode: WorkerMode,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkerMode {
    Check,
    Run,
}

impl Default for ComposeOptions {
    fn default() -> Self {
        Self {
            worker_image: "virgil/vworker:dev".into(),
            // The current vworker has bootstrap assembly but no production adapters.
            worker_mode: WorkerMode::Check,
        }
    }
}

#[derive(Serialize)]
struct Compose {
    services: BTreeMap<String, Service>,
    volumes: BTreeMap<String, Volume>,
}

#[derive(Serialize)]
struct Service {
    image: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    command: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    ports: Vec<String>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    environment: BTreeMap<String, String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    volumes: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    depends_on: Vec<String>,
}

#[derive(Serialize)]
struct Volume {}

pub fn render(reference: &PublishedPlan, options: &ComposeOptions) -> anyhow::Result<String> {
    let mut services = BTreeMap::new();
    services.insert(
        "minio".into(),
        Service {
            image: "quay.io/minio/minio:latest".into(),
            command: Some(vec![
                "server".into(),
                "/data".into(),
                "--console-address".into(),
                ":9001".into(),
            ]),
            ports: vec!["9000:9000".into(), "9001:9001".into()],
            environment: BTreeMap::from([
                ("MINIO_ROOT_USER".into(), "minioadmin".into()),
                ("MINIO_ROOT_PASSWORD".into(), "minioadmin".into()),
            ]),
            volumes: vec!["minio-data:/data".into()],
            depends_on: vec![],
        },
    );
    services.insert(
        "nats".into(),
        Service {
            image: "nats:2.11-alpine".into(),
            command: Some(vec!["-js".into(), "-sd".into(), "/data".into()]),
            ports: vec!["4222:4222".into(), "8222:8222".into()],
            environment: BTreeMap::new(),
            volumes: vec!["nats-data:/data".into()],
            depends_on: vec![],
        },
    );
    services.insert(
        "vworker".into(),
        Service {
            image: options.worker_image.clone(),
            command: Some(vec![
                match options.worker_mode {
                    WorkerMode::Check => "check",
                    WorkerMode::Run => "run",
                }
                .into(),
            ]),
            ports: vec![],
            environment: BTreeMap::from([
                ("VWORKER_PLAN_STORE".into(), reference.store_id.clone()),
                ("VWORKER_PLAN_BUCKET".into(), reference.bucket.clone()),
                ("VWORKER_PLAN_KEY".into(), reference.key.clone()),
                ("VWORKER_PLAN_BLAKE3".into(), reference.digest.clone()),
                ("MINIO_ENDPOINT".into(), "http://minio:9000".into()),
                ("MINIO_REGION".into(), "us-east-1".into()),
                ("MINIO_ACCESS_KEY".into(), "minioadmin".into()),
                ("MINIO_SECRET_KEY".into(), "minioadmin".into()),
                ("MINIO_ALLOW_HTTP".into(), "true".into()),
                ("NATS_URL".into(), "nats://nats:4222".into()),
            ]),
            volumes: vec![],
            depends_on: vec!["minio".into(), "nats".into()],
        },
    );
    let compose = Compose {
        services,
        volumes: BTreeMap::from([
            ("minio-data".into(), Volume {}),
            ("nats-data".into(), Volume {}),
        ]),
    };
    Ok(serde_yaml::to_string(&compose)?)
}
