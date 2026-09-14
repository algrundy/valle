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
    let mut items = Vec::new();
    for runner in &deployment.runners {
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
        let mut service_container = None;
        let mut service_config_map = None;
        if let Some(service) = &runner.service {
            service.validate_for(
                deployment.deployment_id,
                &deployment.world_id,
                &runner.plan.tram_id,
            )?;
            let binding = runner
                .plan
                .bindings
                .first()
                .ok_or_else(|| anyhow::anyhow!("service runner has no binding"))?;
            let native = service.native_for(binding)?;
            let descriptor = &native.descriptor;
            // ConfigMaps are immutable and deployment-scoped. A new revision
            // must never mutate the active revision's service configuration.
            let service_config_name = resource_name(&format!(
                "valle-{}-{}-service-config",
                deployment.deployment_id.simple(),
                runner.plan.tram_id
            ));
            let service_configuration = serde_json::to_string(&native.configuration)?;
            let service_configuration_digest = blake3::hash(service_configuration.as_bytes())
                .to_hex()
                .to_string();

            environment.push(env("VWORKER_RUNTIME_LANE", "service"));
            environment.push(env("VWORKER_SERVICE_ID", &service.service_id));
            environment.push(env(
                "VWORKER_NATIVE_SERVICE_URL",
                &format!("http://127.0.0.1:{}", descriptor.http.port),
            ));
            environment.push(env(
                "VWORKER_NATIVE_SERVICE_LIVENESS_PATH",
                &descriptor.http.liveness_path,
            ));
            environment.push(env(
                "VWORKER_NATIVE_SERVICE_READINESS_PATH",
                &descriptor.http.readiness_path,
            ));
            environment.push(env(
                "VWORKER_NATIVE_SERVICE_AUTH_TOKEN_FILE",
                "/run/valle/service-runtime/auth-token",
            ));

            volume_mounts.extend([
                json!({
                    "name": "service-config",
                    "mountPath": "/run/valle/config",
                    "readOnly": true
                }),
                json!({
                    "name": "service-resources",
                    "mountPath": "/run/valle/resources"
                }),
                json!({
                    "name": "service-auth",
                    "mountPath": "/run/valle/service-runtime",
                    "readOnly": true
                }),
            ]);
            volumes.extend([
                json!({
                    "name": "service-config",
                    "configMap": {
                        "name": service_config_name,
                        "items": [{"key": "service.json", "path": "service.json"}]
                    }
                }),
                json!({
                    "name": "service-resources",
                    "emptyDir": {"medium": "Memory", "sizeLimit": "16Mi"}
                }),
                json!({
                    "name": "service-auth",
                    "secret": {
                        "secretName": config.runtime_secret,
                        "items": [{"key": "service-auth-token", "path": "auth-token"}]
                    }
                }),
            ]);

            service_config_map = Some(json!({
                "apiVersion": "v1",
                "kind": "ConfigMap",
                "metadata": {
                    "name": service_config_name,
                    "namespace": config.namespace,
                    "labels": labels,
                    "annotations": {
                        "valle.dev/service-config-digest": service_configuration_digest
                    }
                },
                "immutable": true,
                "data": {"service.json": service_configuration}
            }));
            service_container = Some(json!({
                "name": "service",
                "image": descriptor.image.pinned_reference(),
                "imagePullPolicy": "IfNotPresent",
                "command": [descriptor.startup.executable.clone()],
                "args": descriptor.startup.arguments.clone(),
                "ports": [{
                    "name": "service-http",
                    "containerPort": descriptor.http.port,
                    "protocol": "TCP"
                }],
                "env": [{
                    "name": "SACT_AUTH_TOKEN_FILE",
                    "value": "/run/valle/service-runtime/auth-token"
                }],
                "securityContext": {
                    "allowPrivilegeEscalation": false,
                    "readOnlyRootFilesystem": true,
                    "capabilities": {"drop": ["ALL"]}
                },
                "volumeMounts": [
                    {
                        "name": "service-config",
                        "mountPath": "/run/valle/config",
                        "readOnly": true
                    },
                    {
                        "name": "service-resources",
                        "mountPath": "/run/valle/resources",
                        "readOnly": true
                    },
                    {
                        "name": "service-auth",
                        "mountPath": "/run/valle/service-runtime",
                        "readOnly": true
                    }
                ],
                "resources": {
                    "requests": {"cpu": "100m", "memory": "128Mi"},
                    "limits": {"cpu": "1", "memory": "512Mi"}
                }
            }));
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
        let mut containers = vec![json!({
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
        })];
        if let Some(container) = service_container {
            containers.push(container);
        }
        let resource = json!({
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
                        "containers": containers,
                        "volumes": volumes
                    }
                }
            }
        });
        if let Some(config_map) = service_config_map {
            items.push(config_map);
        }
        items.push(resource);
    }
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
