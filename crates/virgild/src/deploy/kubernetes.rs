use serde_json::{Value, json};

use crate::deploy::{deploy_config::DeploymentPlan, names::resource_name};

#[derive(Debug, Clone)]
pub struct KubernetesConfig {
    pub namespace: String,
    pub minio_secret: String,
    pub runtime_secret: String,
    pub minio_endpoint: String,
    pub minio_region: String,
    pub minio_allow_http: bool,
    pub minio_read_routes: String,
    pub minio_output_bucket: String,
    pub nats_url: String,
}

/// Renders one Kubernetes deployment per independently scalable tram.
pub fn render(deployment: &DeploymentPlan, config: &KubernetesConfig) -> Value {
    let deployment_id = deployment.deployment_id.to_string();
    let items = deployment
        .trams
        .iter()
        .map(|tram| {
            let name = resource_name(&format!(
                "virgil-{}-{}",
                deployment.subsystem_id, tram.plan.tram_id
            ));
            let labels = json!({
                "app.kubernetes.io/name": "vworker",
                "app.kubernetes.io/instance": name,
                "virgil.dev/deployment-id": deployment_id,
                "virgil.dev/subsystem-id": deployment.subsystem_id,
                "virgil.dev/tram-id": tram.plan.tram_id,
            });
            let mut environment = vec![
                env("VWORKER_PLAN_STORE", tram.object.store_id()),
                env("VWORKER_PLAN_BUCKET", tram.object.bucket()),
                env("VWORKER_PLAN_KEY", tram.object.object_key()),
                env("VWORKER_PLAN_BLAKE3", tram.object.digest().hex()),
                env("VWORKER_DEPLOYMENT_ID", &deployment_id),
                field_env("VWORKER_INSTANCE_ID", "metadata.name"),
                env("VWORKER_CACHE_ROOT", "/var/cache/virgil"),
                env("VWORKER_HEALTH_FILE", "/var/run/virgil/health"),
                env("VWORKER_MINIO_READ_ROUTES", &config.minio_read_routes),
                env("VWORKER_OUTPUT_BUCKET", &config.minio_output_bucket),
                env("MINIO_ENDPOINT", &config.minio_endpoint),
                env("MINIO_REGION", &config.minio_region),
                env("MINIO_ALLOW_HTTP", &config.minio_allow_http.to_string()),
                env("NATS_URL", &config.nats_url),
                secret_env("MINIO_ACCESS_KEY", &config.minio_secret, "access-key"),
                secret_env("MINIO_SECRET_KEY", &config.minio_secret, "secret-key"),
                secret_env(
                    "VWORKER_DESCRIPTOR_KEYS_JSON",
                    &config.runtime_secret,
                    "descriptor-keys-json",
                ),
            ];
            if tram.plan.bindings.iter().any(|binding| {
                binding
                    .capabilities
                    .contains(&virgil_core::components::HostCapability::ReadClickhouse)
            }) {
                environment.push(secret_env(
                    "VWORKER_CLICKHOUSE_URL",
                    &config.runtime_secret,
                    "clickhouse-url",
                ));
            }
            if tram.plan.bindings.iter().any(|binding| {
                binding
                    .capabilities
                    .contains(&virgil_core::components::HostCapability::ReadPostgres)
            }) {
                environment.push(secret_env(
                    "VWORKER_POSTGRES_URL",
                    &config.runtime_secret,
                    "postgres-url",
                ));
            }
            json!({
                "apiVersion": "apps/v1",
                "kind": "Deployment",
                "metadata": {
                    "name": name,
                    "namespace": config.namespace,
                    "labels": labels,
                    "annotations": {
                        "virgil.dev/manifest-digest": deployment.manifest_digest,
                        "virgil.dev/plan-digest": tram.object.digest().hex(),
                        "virgil.dev/maximum-replicas": tram.maximum_replicas.to_string(),
                    }
                },
                "spec": {
                    "replicas": tram.desired_replicas,
                    "selector": {"matchLabels": labels},
                    "template": {
                        "metadata": {"labels": labels},
                        "spec": {
                            "automountServiceAccountToken": false,
                            "securityContext": {
                                "runAsNonRoot": true,
                                "seccompProfile": {"type": "RuntimeDefault"}
                            },
                            "containers": [{
                                "name": "vworker",
                                "image": deployment.container.image,
                                "imagePullPolicy": "IfNotPresent",
                                "args": deployment.container.args,
                                "env": environment,
                                "securityContext": {
                                    "allowPrivilegeEscalation": false,
                                    "readOnlyRootFilesystem": true,
                                    "capabilities": {"drop": ["ALL"]}
                                },
                                "volumeMounts": [
                                    {"name": "cache", "mountPath": "/var/cache/virgil"},
                                    {"name": "runtime", "mountPath": "/var/run/virgil"}
                                ],
                                "startupProbe": {
                                    "exec": {"command": ["vworker", "health"]},
                                    "failureThreshold": 30,
                                    "periodSeconds": 2
                                },
                                "readinessProbe": {
                                    "exec": {"command": ["vworker", "health"]},
                                    "periodSeconds": 10
                                },
                                "livenessProbe": {
                                    "exec": {"command": ["vworker", "health"]},
                                    "periodSeconds": 30,
                                    "failureThreshold": 3
                                },
                                "resources": {
                                    "requests": {"cpu": "100m", "memory": "128Mi"},
                                    "limits": {"cpu": "1", "memory": "512Mi"}
                                }
                            }],
                            "volumes": [
                                {"name": "cache", "emptyDir": {"sizeLimit": "512Mi"}},
                                {"name": "runtime", "emptyDir": {"sizeLimit": "1Mi"}}
                            ]
                        }
                    }
                }
            })
        })
        .collect::<Vec<_>>();
    json!({"apiVersion":"v1","kind":"List","items":items})
}

fn env(name: &str, value: &str) -> Value {
    json!({"name":name,"value":value})
}
fn secret_env(name: &str, secret: &str, key: &str) -> Value {
    json!({"name":name,"valueFrom":{"secretKeyRef":{"name":secret,"key":key}}})
}
fn field_env(name: &str, field_path: &str) -> Value {
    json!({"name":name,"valueFrom":{"fieldRef":{"fieldPath":field_path}}})
}
