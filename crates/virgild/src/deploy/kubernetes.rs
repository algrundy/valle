use serde_json::{Value, json};

use crate::deploy::{deploy_config::DeploymentReceipt, names::resource_name};

#[derive(Debug, Clone)]
pub struct KubernetesConfig {
    pub namespace: String,
    pub minio_secret: String,
    pub minio_endpoint: String,
    pub minio_region: String,
    pub minio_allow_http: bool,
    pub nats_url: String,
}

/// Produces a Kubernetes `List` accepted by `kubectl apply -f -` and K3s.
///
/// Virgild remains unprivileged: it creates this desired-state artifact. A
/// separate cluster agent owns credentials and applies it to K3s.
pub fn render(receipt: &DeploymentReceipt, config: &KubernetesConfig) -> Value {
    let deployment_id = receipt.deployment_id.to_string();
    let items = receipt
        .workers
        .iter()
        .map(|worker| {
            let name = resource_name(&format!(
                "virgil-{}-{}",
                receipt.intent.subsystem_id, worker.worker_id
            ));
            let labels = json!({
                "app.kubernetes.io/name": "vworker",
                "app.kubernetes.io/instance": name,
                "virgil.dev/deployment-id": deployment_id,
                "virgil.dev/subsystem-id": receipt.intent.subsystem_id,
                "virgil.dev/worker-id": worker.worker_id,
            });
            json!({
                "apiVersion": "apps/v1",
                "kind": "Deployment",
                "metadata": {
                    "name": name,
                    "namespace": config.namespace,
                    "labels": labels,
                    "annotations": {
                        "virgil.dev/manifest-digest": receipt.intent.manifest_digest,
                        "virgil.dev/plan-digest": worker.plan_digest,
                        "virgil.dev/maximum-replicas": worker.maximum_replicas.to_string(),
                    }
                },
                "spec": {
                    "replicas": worker.desired_replicas,
                    "selector": { "matchLabels": labels },
                    "template": {
                        "metadata": { "labels": labels },
                        "spec": {
                            "containers": [{
                                "name": "vworker",
                                "image": receipt.intent.container.image,
                                "imagePullPolicy": "IfNotPresent",
                                "args": receipt.intent.container.args,
                                "env": [
                                    env("VWORKER_PLAN_BUCKET", &worker.plan_bucket),
                                    env("VWORKER_PLAN_KEY", &worker.plan_key),
                                    env("VWORKER_PLAN_BLAKE3", &worker.plan_digest),
                                    env("MINIO_ENDPOINT", &config.minio_endpoint),
                                    env("MINIO_REGION", &config.minio_region),
                                    env("MINIO_ALLOW_HTTP", &config.minio_allow_http.to_string()),
                                    env("NATS_URL", &config.nats_url),
                                    secret_env("MINIO_ACCESS_KEY", &config.minio_secret, "access-key"),
                                    secret_env("MINIO_SECRET_KEY", &config.minio_secret, "secret-key"),
                                ],
                                "readinessProbe": {
                                    "exec": { "command": ["vworker", "check"] },
                                    "initialDelaySeconds": 2,
                                    "periodSeconds": 30,
                                },
                                "resources": {
                                    "requests": { "cpu": "100m", "memory": "128Mi" },
                                    "limits": { "cpu": "1", "memory": "512Mi" },
                                }
                            }]
                        }
                    }
                }
            })
        })
        .collect::<Vec<_>>();

    json!({
        "apiVersion": "v1",
        "kind": "List",
        "items": items,
    })
}

/// Render directly from the immutable object published by `Deployer`.
pub fn render_intent(
    intent: &crate::deploy::deploy_config::DeploymentIntent,
    config: &KubernetesConfig,
) -> Value {
    let receipt = DeploymentReceipt {
        deployment_id: intent.deployment_id,
        intent: intent.clone(),
        workers: intent.workers.clone(),
        retained_roles: vec![],
        // Rendering directly from a published `DeploymentIntent` has no
        // access to component plans; they are not needed for rendering.
        component_plans: vec![],
    };
    render(&receipt, config)
}

fn env(name: &str, value: &str) -> Value {
    json!({ "name": name, "value": value })
}

fn secret_env(name: &str, secret: &str, key: &str) -> Value {
    json!({
        "name": name,
        "valueFrom": {
            "secretKeyRef": { "name": secret, "key": key }
        }
    })
}
