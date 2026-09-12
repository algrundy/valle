use serde_json::{Value, json};

use crate::deploy::names::resource_name;
use crate::proto::deploy::DeploymentPlan;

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

/// Renders one Kubernetes deployment per independently scalable system runner.
pub fn render(deployment: &DeploymentPlan, config: &KubernetesConfig) -> anyhow::Result<Value> {
    let deployment_id = deployment.deployment_id.to_string();
    let items = deployment
        .runners
        .iter()
        .map(|runner| -> anyhow::Result<Value> {
            let name = resource_name(&format!(
                "valle-{}-{}",
                deployment.world_id, runner.plan.tram_id
            ));
            let labels = json!({
                "app.kubernetes.io/name": "vworker",
                "app.kubernetes.io/instance": name,
                "valle.dev/deployment-id": deployment_id,
                "valle.dev/world-id": deployment.world_id,
                "valle.dev/runner-id": runner.plan.tram_id,
            });
            let mut environment = vec![
                env("VWORKER_PLAN_STORE", runner.object.store_id()),
                env("VWORKER_PLAN_BUCKET", runner.object.bucket()),
                env("VWORKER_PLAN_KEY", runner.object.object_key()),
                env("VWORKER_PLAN_BLAKE3", runner.object.digest().hex()),
                env("VWORKER_DEPLOYMENT_ID", &deployment_id),
                // Event-driven runtime status needs its own identity and
                // runtime kind; a worker must never infer these by parsing
                // its own pod name. Pod UID is used for instance identity
                // rather than name: it is the identity Kubernetes itself
                // treats as unique, unlike a Deployment-managed pod's name.
                env("VWORKER_RUNTIME_KIND", "kubernetes"),
                field_env("VWORKER_INSTANCE_ID", "metadata.uid"),
                field_env("VWORKER_INSTANCE_NAME", "metadata.name"),
                env("VWORKER_CACHE_ROOT", "/var/cache/valle"),
                env("VWORKER_HEALTH_FILE", "/var/run/valle/health"),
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
            let mut volume_mounts = vec![
                json!({"name": "cache", "mountPath": "/var/cache/valle"}),
                json!({"name": "runtime", "mountPath": "/var/run/valle"}),
            ];
            let mut volumes = vec![
                json!({"name": "cache", "emptyDir": {"sizeLimit": "512Mi"}}),
                json!({"name": "runtime", "emptyDir": {"sizeLimit": "1Mi"}}),
            ];
            if let Some(service) = &runner.service {
                service.validate_for(
                    deployment.deployment_id,
                    &deployment.world_id,
                    &runner.plan.tram_id,
                )?;
                environment.push(env("VWORKER_RUNTIME_LANE", "service"));
                environment.push(env("VWORKER_SERVICE_ID", &service.service_id));
                if !service.sealed_resources.is_empty() {
                    environment.push(env(
                        "VWORKER_SEALED_RESOURCES_JSON",
                        &serde_json::to_string(&service.sealed_resources)?,
                    ));
                    environment.push(env(
                        "VWORKER_SERVICE_IDENTITY_FILE",
                        "/run/secrets/valle/service-identity.age",
                    ));
                    volume_mounts.push(json!({
                        "name": "service-identity",
                        "mountPath": "/run/secrets/valle",
                        "readOnly": true
                    }));
                    volumes.push(json!({
                        "name": "service-identity",
                        "secret": {
                            "secretName": config.runtime_secret,
                            "items": [{
                                "key": "service-identity",
                                "path": "service-identity.age"
                            }]
                        }
                    }));
                }
            } else {
                if runner.plan.bindings.iter().any(|binding| {
                    binding
                        .capabilities
                        .contains(&valle_core::components::HostCapability::ReadClickhouse)
                }) {
                    environment.push(secret_env(
                        "VWORKER_CLICKHOUSE_URL",
                        &config.runtime_secret,
                        "clickhouse-url",
                    ));
                }
                if runner.plan.bindings.iter().any(|binding| {
                    binding
                        .capabilities
                        .contains(&valle_core::components::HostCapability::ReadPostgres)
                }) {
                    environment.push(secret_env(
                        "VWORKER_POSTGRES_URL",
                        &config.runtime_secret,
                        "postgres-url",
                    ));
                }
            }
            Ok(json!({
                "apiVersion": "apps/v1",
                "kind": "Deployment",
                "metadata": {
                    "name": name,
                    "namespace": config.namespace,
                    "labels": labels,
                    "annotations": {
                        "valle.dev/manifest-digest": deployment.manifest_digest,
                        "valle.dev/plan-digest": runner.object.digest().hex(),
                        "valle.dev/baseline-replicas": runner.replicas.baseline.to_string(),
                        "valle.dev/minimum-replicas": runner.replicas.minimum()?.to_string(),
                        "valle.dev/maximum-replicas": runner.replicas.maximum()?.to_string(),
                    }
                },
                "spec": {
                    // A future Kubernetes actuator patches this from PostgreSQL's
                    // live `desired_replicas`; the immutable plan only renders the
                    // candidate's starting (baseline) capacity.
                    "replicas": runner.replicas.baseline,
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
                                "volumeMounts": volume_mounts,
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
                            "volumes": volumes
                        }
                    }
                }
            }))
        })
        .collect::<anyhow::Result<Vec<_>>>()?;
    Ok(json!({"apiVersion":"v1","kind":"List","items":items}))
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
