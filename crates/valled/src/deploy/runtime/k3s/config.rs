use std::time::Duration;

use crate::{
    deploy::kubernetes::KubernetesConfig,
    proto::aux::{boolean, optional, required},
};

/// Everything the k3s runtime needs to turn a published plan into running
/// pods. Read from the process environment; nothing here is a kubeconfig
/// file, because `kubectl` is left to resolve its own cluster the ordinary
/// way (`KUBECONFIG`, in-cluster service account, or `~/.kube/config`).
#[derive(Debug, Clone)]
pub struct K3sRuntimeConfig {
    pub kubectl_binary: String,
    pub namespace: String,
    /// How long `kubectl rollout status` is given to report a runner's
    /// Deployment complete during initial actuation.
    pub rollout_timeout: Duration,
    pub health_poll: Duration,
    /// How long a terminating pod is given to stop on its own. Mirrors the
    /// rendered `terminationGracePeriodSeconds`; Kubernetes, not Valled,
    /// enforces it.
    pub shutdown_grace: Duration,
    pub stream_max_age: Duration,
    /// Where the control plane itself reaches NATS, which is not necessarily
    /// where a pod reaches it (`kubernetes.nats_url`).
    pub control_nats_url: String,
    pub kubernetes: KubernetesConfig,
    /// How routed deployments get their Vroster. Absent when
    /// `VALLE_ROUTER_IMAGE` is unset; a routed deployment then cannot activate.
    pub router: Option<super::RouterRuntimeConfig>,
}

impl K3sRuntimeConfig {
    pub fn from_environment() -> anyhow::Result<Self> {
        let namespace = optional("VALLE_KUBERNETES_NAMESPACE", "valle");
        Ok(Self {
            kubectl_binary: optional("VALLE_KUBECTL_BINARY", "kubectl"),
            namespace: namespace.clone(),
            rollout_timeout: Duration::from_secs(
                optional("VALLE_K3S_ROLLOUT_TIMEOUT_SECONDS", "90").parse()?,
            ),
            health_poll: Duration::from_millis(
                optional("VALLE_K3S_HEALTH_POLL_MS", "1000").parse()?,
            ),
            shutdown_grace: Duration::from_secs(
                optional("VALLE_K3S_SHUTDOWN_GRACE_SECONDS", "30").parse()?,
            ),
            stream_max_age: Duration::from_secs(
                optional("VALLE_STREAM_MAX_AGE_SECONDS", "86400").parse()?,
            ),
            control_nats_url: optional("NATS_URL", "nats://127.0.0.1:4222"),
            kubernetes: KubernetesConfig {
                namespace,
                minio_secret: optional("VALLE_MINIO_SECRET", "valle-minio"),
                // Carries the descriptor keys, the service auth token, and
                // the sealed-resource identity, so a plan never renders any
                // of them into an environment value.
                runtime_secret: optional("VALLE_RUNTIME_SECRET", "valle-worker-runtime"),
                // The in-cluster endpoint a pod dials, which is not the
                // control plane's own `MINIO_ENDPOINT` when Valled runs
                // outside the cluster.
                minio_endpoint: std::env::var("VALLE_CONTAINER_MINIO_ENDPOINT")
                    .or_else(|_| required("MINIO_ENDPOINT"))?,
                minio_region: optional("MINIO_REGION", "us-east-1"),
                minio_allow_http: boolean("MINIO_ALLOW_HTTP", false)?,
                minio_read_routes: optional(
                    "VWORKER_MINIO_READ_ROUTES",
                    "primary:valle-plans,primary:valle-evidence,primary:valle-components",
                ),
                minio_output_bucket: optional("VWORKER_OUTPUT_BUCKET", "valle-results"),
                nats_url: optional("VALLE_CONTAINER_NATS_URL", "nats://nats:4222"),
            },
            router: match std::env::var("VALLE_ROUTER_IMAGE") {
                Ok(image) if !image.trim().is_empty() => Some(super::RouterRuntimeConfig {
                    image,
                    database_secret: optional("VALLE_ROUTER_DATABASE_SECRET", "valle-vroster-db"),
                    database_secret_key: optional("VALLE_ROUTER_DATABASE_SECRET_KEY", "DATABASE_URL"),
                    allow_insecure_development: boolean(
                        "VALLE_ROUTER_ALLOW_INSECURE_DEVELOPMENT",
                        false,
                    )?,
                }),
                _ => None,
            },
        })
    }
}
